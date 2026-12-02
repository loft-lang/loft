<!-- reference for the loft-write skill: read for an interface, a multi-line string, loop attributes or cursors, `main` with arguments, or the CLI -->
# loft-write: program shape and less common syntax

The syntax half of the [loft-write skill](../SKILL.md) that a short program rarely needs.  Read
it when you declare an interface or a bounded generic, write a multi-line backtick string, use
a loop attribute (`v#index`, `v#remove`) or a cursor (`v as iterator<T>`), take command-line
arguments in `main`, or run loft by hand.

## Interfaces and bounded generics

```grammar
interface Comparable {
  fn less_than(self: Self, other: Self) -> boolean
  fn greater_than(self: Self, other: Self) -> boolean { other.less_than(self) }
}

fn find_min<T: Comparable>(v: vector<T>) -> T { ... }
```

Structural satisfaction: if the required (bodyless) methods exist, the type satisfies the
interface; any `fn` member with a `{ … }` body supplies a default that the type inherits when
omitted and overrides when it defines its own `fn` (`@FR-G-Default`; `operator` members stay
signature-only).
No `impl` block needed. The built-in interfaces are `Ordered`, `Equatable`, `Addable`,
`Numeric`, `Subtractable`, `Scalable`, `Printable` and `Walkable`; each permits exactly the
operations the Generics chapter's table lists (`tests/docs/25-generics.loft` — `Addable` is
`+` only, `Numeric` is `*` and unary `-`, and no built-in type is `Scalable`).  EVERY type — a
struct, vector, tuple, enum — is `Equatable` (@C91).

## Backtick strings (`` `...` ``)

**Multi-line.** Supports `{expr}` interpolation. Bare `"` is literal.
Every line drops the indentation of the FIRST line after the opening backtick (not the
smallest one, and not the closing backtick's column): start that line at the column the text
should count from.  The newline before the closing backtick is dropped too.

<!-- from tests/reference/skill-constants.loft -->
```loft
SHADER = `
  #version 330 core
  void main() {{
      gl_Position = vec4(0.0, 0.0, 0.0, 1.0);
  }}
`;   // a backtick string is a format string too: a literal brace is doubled
```

## Loop attributes

```grammar
for v in collection {
    v#index    // 0-based position (vector, slice, rev, sorted, hash in key order); byte offset (text)
    v#count    // iterations completed so far (all types)
    v#first    // true for first element (all types)
    v#last     // true for the last element; refused on a filtered loop, hash, spatial, trie
    v#next     // byte offset after current char (text only)
    v#remove   // remove current element (plain or filtered; vector, slice or keyed collection)
    v#break    // leave THIS loop (a jump, not a value)
}
```

`#index` is NOT supported on `index` collections — use `#count` there.  An enum without
fielded variants is walked too: `for c in Color`, `for c in Green..`, `rev(Color)`.

**A cursor** is any source a `for` walks, made with `as`: `it = v as iterator<integer>`.  The
loop and every function handed `it` step the same stream: `next(it) ?? break`, `peek(it)`
(the next item, left in place), `it#break` from a helper ends the caller's `for x in it`.  What
a cursor keeps is in its type — `it#count` needs `iterator<T[#count]>`, a helper that breaks
takes `iterator<T[#break]>`, and the error names the missing one.  The full rules:
[LOFT_CONTROL.md § Custom iterators](../../../../doc/claude/LOFT_CONTROL.md#custom-iterators-i13), `formal/iteration.md`.


## The entry point, and reading arguments

```grammar
fn main() { println("hi"); }                 // the usual form
fn main(args: vector<text>) {                // the invocation arguments
  for a in args { println(a); }              // `loft p.loft Ada Grace` → Ada, Grace
}
```

**One `vector<text>` parameter is the ONLY supported shape.** It works on both backends.
Any other spelling is a clean compile error (*"`main` takes no parameters, or one
`vector<text>` …"*; guard `tests/main_signature.rs`). There is
no `args()` builtin.

A file with no `main` is a library: the interpreter runs nothing, and `--native`
compile-checks it rather than linking.

## CLI invocation

```bash
loft --interpret --path /path/to/repo/ file.loft            # interpreter
loft --native --path /path/to/repo/ file.loft               # compile + run native
loft --native-wasm out.wasm --path /path/to/repo/ file.loft # compile to wasm
```

`--path` takes the directory containing `default/`; a trailing slash is optional.

