# Parser rejects a valid regex literal after an unbraced control-flow header (`invalid number literal`)

## Summary

QuickJS-NG rejects a valid regex literal when it is the first token of an
unbraced `if` / `for` / `while` body inside an object-literal method or an
arrow-function body:

```js
({m(){if(1)/[0-9a]/}})
```

```text
SyntaxError: invalid number literal
    at <input>:1:16
```

Node 24.22.1 accepts the same source. The bug is a regex-literal vs division
ambiguity in `js_parse_skip_parens_token()`, not a numeric-literal or
numeric-separator issue.

## Environment

- quickjs-ng **v0.18.0** (also reproduced with the official
  `qjs-windows-x86_64` v0.18.0 release binary)
- rquickjs 0.15.0 / rquickjs-sys 0.15.0 (bundles QuickJS-NG 0.18.0)
- Windows x86_64
- Node v24.22.1 as the reference parser

## Reproducer

Smallest pure-syntax form (script or module):

```js
({m(){if(1)/[0-9a]/}})
```

```text
qjs -C repro.js  -> SyntaxError: invalid number literal at 1:16
qjs -m repro.mjs -> SyntaxError: invalid number literal at 1:16
node --check     -> exit 0
```

The smallest form that reproduces through rquickjs's `Module::declare` path
(an import forces module linking to compile the object method body):

```js
import"x";({m(){if(1)/[0-9a]/}})
```

```text
Error: invalid number literal
    at repro:1:26
```

Column 26 points at the `9a` boundary inside `[0-9a]`.

The original occurrence was a claude.ai vendor chunk
(`shared-m-501-Dm27HrN3.js`, line 50, column 25580):

```js
for(let[e,t]of Object.entries(g$(n.byViewer)?n.byViewer:{}))/^[0-9a-z-]{1,64}\|[0-9a-z-]{1,64}$/.test(e)&&(r[e]=Go(r[e]??yW,jh(t)));
```

## Expected behavior

The source is valid JavaScript:

- `({ ... })` is a parenthesised object literal, not an arrow parameter list.
- `m(){}` is an object method.
- `if(1)` has an unbraced body.
- `/.../` is a regex literal as that body statement.

Expected: parse and evaluate normally.

## Actual behavior

QuickJS-NG reports `invalid number literal` at the `9a` in `[0-9a]`. The
reported column is exactly where the numeric token `9` is followed by the
identifier `a`.

## Why this is a regex/division ambiguity

Relevant code in `quickjs.c`:

```c
static bool is_regexp_allowed(int tok)
{
    switch (tok) {
    ...
    case ')':
    case ']':
    case '}': /* XXX: regexp may occur after */
    case TOK_IDENT:
        return false;
    default:
        return true;
    }
}
```

`js_parse_skip_parens_token()` scans a parenthesised expression to decide
whether it could be arrow-function parameters. On `/` or `/=` it does:

```c
if (is_regexp_allowed(last_tok)) {
    s->buf_ptr -= tok_len;
    if (js_parse_regexp(s)) {
        /* XXX: should clear the exception */
        goto done;
    }
}
```

For the reproducer, the scan reaches:

```text
( { m ( ) { if ( 1 ) / [ 0 - 9 a ] / } } )
                            ^ last_tok is ')'
```

`last_tok` is `')'`, and `is_regexp_allowed(')')` returns false. The `/` is
left as a division operator, so the normal tokenizer reads the regex body as
source. In `0-9a`, `9a` is a number literal immediately followed by an
identifier, producing `invalid number literal`.

After a control-flow header such as `if (...)`, `for (...)`, or `while (...)`,
a `/` is a regular expression literal, not division. The lookahead only sees
the previous token, so it cannot make that distinction.

## Why the `import` form is needed for rquickjs

Without the import, rquickjs's `Module::declare` accepts the 22-byte snippet.
QuickJS appears to defer compiling the object method body; the body is never
called, so the bad lookahead never runs. Any import declaration (even a bare
`import"x";`) makes module linking compile the body and exposes the bug.

The import is not the root cause. Standalone `qjs` fails on the same source
with no import at all, in both `-C` (script) and `-m` (module) modes.

## Reduced controls

| Variant | `qjs` 0.18.0 | rquickjs `Module::declare` | Node `--check` |
|---|---|---|---|
| `({m(){if(1)/[0-9a]/}})` | **invalid number literal** at 1:16 | OK (lazy body) | OK |
| `(()=>{if(1)/[0-9a]/})` | **invalid number literal** | OK (lazy body) | OK |
| `import"x";({m(){if(1)/[0-9a]/}})` | **invalid number literal** at 1:26 | **invalid number literal** at 1:26 | OK |
| `import"x";({m(){if(1){/[0-9a]/}}})` | post-parse load error | post-parse load error | OK |
| `import"x";({m(){if(1)(/[0-9a]/)}})` | post-parse load error | post-parse load error | OK |
| `import"x";({m(){if(1)/[0-9]/}})` | post-parse load error | post-parse load error | OK |
| `import"x";({m(){if(1)/[a-z0-9]/}})` | post-parse load error | post-parse load error | OK |
| `import"x";({m(){if(1)/[0-9A]/}})` | **invalid number literal** | **invalid number literal** | OK |
| `export{};({m(){if(1)/[0-9a]/}})` | **invalid number literal** | OK (lazy body) | OK |

Additional observations:

- The trigger is `0-9` followed by a letter or another range:
  `[0-9a]`, `[0-9a-z]`, `[0-9A-Z]`, `[0-9abc]`, and `[0-9a-z-]` fail.
  `[0-9]`, `[a-z]`, `[a-z0-9]`, and `[A-Za-z0-9]` parse.
- Braces around the control-flow body, parentheses around the regex, an
  assignment (`var r=/.../`), or `new RegExp(...)` avoid the bug.
- The failing forms are expression contexts that trigger the parenthesised
  lookahead: an arrow-function body (`(()=>{if(1)/[0-9a]/})`) or an
  object-literal method (`({m(){...}})`) with an unbraced control-flow header.
  A plain function declaration, a class method, and a top-level `if` did not
  reproduce.

## Related

- https://github.com/quickjs-ng/quickjs/issues/1886
- https://github.com/quickjs-ng/quickjs/pull/1887

These are the same `js_parse_skip_parens_token()` / `is_regexp_allowed()`
lookahead mechanism, but the upstream report is the template-literal case
(`(a = \`8\` / 2) => a`), not this `if(1)/[0-9a]/` case. As of 2026-11-30,
GitHub issue search for `is_regexp_allowed` returns only #1886/#1887; there is
no exact issue for the unbraced control-flow-body form, and
`test262_errors.txt` has no entry for it.

`/` after a template literal inside parentheses is scanned as a regexp because
`is_regexp_allowed()` does not list `TOK_TEMPLATE`. That is the mirror image of
this case (template → regexp instead of `)` → division) and comes from the same
`js_parse_skip_parens_token()` / `is_regexp_allowed()` lookahead.
- #1398 fixed a related deferred-parse-error symptom with private names
  (`(this.#x / 2)`).

## Suggested fix

- Make `is_regexp_allowed()` context-aware for `)` (and the already-marked
  `}` case). In `js_parse_skip_parens_token()`, track whether a `)` closes an
  `if` / `for` / `while` / `with` header; after such a `)`, a regex literal is
  a valid statement body.
- Alternatively, when the lookahead sees a `/` it cannot classify, fall back
  to the full parser instead of committing to the division reading.
- Add a regression test for `({m(){if(1)/[0-9a]/}})`, plus `for`/`while`
  variants and the `import"x";...` module form.

## Workarounds

- Wrap the control-flow body in braces: `if(1){/[0-9a]/}`
- Parenthesise the regex: `if(1)(/[0-9a]/)`
- Assign the regex to a variable or use `new RegExp(...)`.

## Additional context

Checked against quickjs-ng v0.18.0 (latest release as of 2026-11-29) and the
post-v0.18.0 commit log. No related parser/regex fix was present. The
`js_parse_skip_parens_token()` comment already says “XXX: no longer works if
regexps are present”, and `case '}': /* XXX: regexp may occur after */`
acknowledges the same class of problem.
