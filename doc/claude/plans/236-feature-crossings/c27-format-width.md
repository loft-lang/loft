<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# @PLN236 C27 — a width a type reads

Raised by the owner on 2026-12-09, beside C23 (internal names) rather than inside it: can
`{t:#}`, and then `{t:80}`, express how a type of the program lays out its data — a table that
fits itself to 80 columns?  It belongs to the formatting family (`(F-Spec)`, `(F-Mode)`) and to
C11's ruling that a type's own `operator to_text` wins everywhere
([c11-one-rendering.md](c11-one-rendering.md)).  Cells:
[`probes/c27-format-width/`](probes/c27-format-width/), main @ `3a1ff6f65`, both backends.

## What a type's own rendering receives today

`(F-Spec)`: a type with `operator to_text(self, spec: text)` owns the rest of its spec; the
front — a fill, an alignment, a width — pads what it returns.  So:

| The hole | What `to_text(t, spec)` gets | Cell |
|---|---|---|
| `{t:#}`, `{t:size}` | `"#"`, `"size"` | `f01` |
| `{t:>10#}` | `"#"`, the answer right-aligned in 10 | `f01` |
| `{t:8}`, `{t:20rows}` | `""` padded to 8; `"rows"` padded to 20 | `f03` |
| `{t:080}`, `{t:-5}` | `"080"`, `"-5"` — not a width for a type that owns its spec | `f03` |
| `{t:w}`, `w` a variable | the text `"w"`; `{n:w}` reads the variable for a number | `f03` |
| `{d:#}`, `d` a struct holding a Table | the struct's spaced form; the Table inside gets `""` (C11's design: a nested value is asked with the empty spec) | `f04` |

On the built-in types `#` is the alternate form: `{255:#x}` is `0xff`, `{v:#}` a vector's
spaced form, `{n:#}` on a plain integer nothing (`f02`).  A `#` that a type reads as "its row
count" means something else per type, and does not carry through a container.

**The type never sees the width.**  A table that lays itself out to the width has only a named
spec (`{t:cols80}`), the `080` quirk, or a method (`t.render(80)`); a width known at run time
cannot go into a spec.

## What other languages hand a type

Run ([`langs/run.sh`](probes/c27-format-width/langs/run.sh)):

| Language | A type's formatter receives | A size |
|---|---|---|
| Rust `Display` | `f.width()`, `f.precision()`, `f.alternate()` — `{t:#40.3}` gives `Some(40)`, `true`, `Some(3)`; nothing pads unless the type asks | `{} rows` of `t.rows.len()` |
| Go `fmt.Formatter` | the verb, `f.Width()`, `f.Flag('#')` — `%40v` gives `40` | `%d rows` of `len(t.Rows)` |
| Java `Formattable` | flags, width, precision as numbers — `%-40.3s` gives `1`, `40`, `3` | another argument |
| Python `__format__` | the spec text — `'80'`, `'>10'`; a spec is still a rendering (`{d:%Y-%m}` is `2026-12`) | `{len(t.rows)} rows` |

Read, not run: C#'s `IFormattable` gets the format string, and the alignment `{0,40}` is
applied outside the type.  The one spec that selects another aspect of a value is Go's `%T`
(the type's name), and it is the language's.  **No language uses a spec to choose a different
value: a size is its own expression** — in loft `"{len(t)} rows"` with `fn len(self: Table)`,
both backends (`f09`).

## The alternatives

| | How a table learns "80" | What it costs |
|---|---|---|
| **A** as now | a named spec, `080`, or a method | a run-time width cannot reach the type through a hole |
| **B** the type owns the whole spec, width included (Python) | `to_text(t, "80")` | the type pads itself; `time`'s `{dt:>12date}` — the one library with a spec-taking `to_text`, beside 12 suite files — loses the padding it relies on |
| **C** a third parameter, the padding kept (Rust, Go, Java) | `operator to_text(self: T, spec: text, width: integer)` gets `80`, or `0` without a width | the shape is refused today (`f07`); the build admits it and passes the parsed width, a number or a variable |

**Recommended: C.**  A width is a minimum — `{"abcdef":3}` stays `abcdef` (`f08`) — so the
padding that follows changes nothing for a table that fills its width, and every two-parameter
type keeps its answers.  Only the type knows a multi-line layout: the language pads a
multi-line text by its whole length, so `"line1\nline2"` in 14 moves only its last line
(`f08`).  `0` for no width is `(F-Spec)`'s own "a width at or below zero asks for no padding".
The rest of the spec — `#`, `.3`, a word — keeps reaching the type as text, as it does today;
Rust, Go and Java split them out because their specs are fixed, and loft's spec is the type's.

## The rules C needs

1. **What the parameter holds**: the hole's width, a number or a variable in scope; `0` without
   one.  `t as text` hands `""` and `0`.  *(follows from today's parse)*
2. **The language still pads the answer**: a width is a minimum, so an answer that fills it
   comes back unchanged; `{t:30compact}` pads a short answer as today.  *(measured, `f08`)*
3. **One `operator to_text` per type**, its shape deciding what it receives: `(self)` nothing,
   `(self, spec)` the spec, `(self, spec, width)` both.  Today two shapes leave the spec form
   unreachable — every spec is refused (`f06`).  *(new)*
4. **The width is the hole's own**: `{tables:60}` pads the vector's text, and each table inside
   gets `""` and `0` — C11's empty spec for a nested value.  *(measured, `f04`)*
5. **A generic instance hands it on**: `fn show<T: Printable>(x: T) { "{x:40}" }` passes 40, as
   a direct hole does.  Today an instance drops the spec (`f05`).  *(new; needs the defect below)*

## A full example

```loft
struct Row { name: text, count: integer }
struct Table { title: text, rows: vector<Row> }

// The width the table takes when the hole names none: the title, or the longest row.
fn natural(self: Table) -> integer {
  w = len(self.title);
  for r in self.rows { if len(r.name) + 9 > w { w = len(r.name) + 9; } }
  w
}

// C: `width` is the width the hole parsed, 0 when it names none; `spec` the rest, as today.
operator to_text(self: Table, spec: text, width: integer) -> text {
  w = if width > 0 { width } else { natural(self) };
  name_w = w - 9;
  out = "";
  if spec != "compact" {
    rule = "";
    for _ in 0..w { rule += "-"; }
    out = "{self.title:^w}\n{rule}\n";
  }
  for r in self.rows {
    n = if len(r.name) > name_w { r.name.char_slice(0, name_w - 1) + "~" } else { r.name };
    out += "{n:<name_w} {r.count:>8}\n";
  }
  out[..len(out) - 1]
}

fn main() {
  t = Table { title: "stores", rows: [Row { name: "main", count: 1204 },
      Row { name: "textures and meshes", count: 88 }, Row { name: "log", count: 7 }] };
  cols = 40;
  println("{t}");             // width 0: the table's own, 28
  println("{t:40}");          // 40
  println("{t:cols}");        // 40, from the variable
  println("{t:20}");          // 20: a long name is cut
  println("{t:30compact}");   // no title or rule; 30
  println("{len(t.rows)} rows");   // a size is its own value, not a spec
}
```

Its output (each line ends at `|`):

```
           stores           |
----------------------------|
main                    1204|
textures and meshes       88|
log                        7|
                 stores                 |      {t:40}, and {t:cols} alike
----------------------------------------|
main                                1204|
textures and meshes                   88|
log                                    7|
       stores       |
--------------------|
main            1204|
textures a~       88|
log                7|
main                      1204|      {t:30compact}
textures and meshes         88|
log                          7|
```

C is not built, so the output was produced by `f10`: the same body as an ordinary function,
called with what each hole would hand it and padded as the hole pads (`{t:40}` is
`"{layout(t, "", 40):40}"`), both backends; the widths were worked by hand (the natural width
is max(6, 19 + 9) = 28; at 20 a name gets 11 characters, `textures a~`).

## Found on the way

- **A generic instance drops a type's spec** (`f05`, both backends, no diagnostic):
  `{x:#}` in `fn show<T: Printable>` asks Table's `to_text` with `""` and prints `table<>`,
  where the same hole outside it prints `2 rows`.  `(G-Mono)` makes the instance the concrete
  program, `(F-Spec)` hands the spec to a type that owns it, and C11 names "a generic" among the
  places the override wins.  A defect the rules answer.
- **Two shapes of `to_text` hide the spec form** (`f06`): `to_text(self)` wins and `{t:x}` is
  refused.  No rule says which shape a hole picks; rule 3 above is the proposal.
- **A variable width is stated nowhere**: `(F-Spec)` writes a width as digits; `{n:w}` reads a
  variable for a number, the refusal of a bad spec says *"a number, or a variable in scope"*, and
  a type that owns its spec gets the text `"w"` (`f03`).
- **`#` with nothing after it is accepted and ignored** on an integer and on a type with only
  `to_text(self)` — `#` is in the grammar, so the rules allow it.

## Measured, and assumed

Measured: `f01`–`f10` on both backends; the four languages run; the definitions counted (one
library, `time`, defines a spec-taking `to_text`; 12 suite files).  Assumed: C's cost — one more
admitted shape, and the parser handing over the width it already parses — is estimated, not
built; rules 3 and 5 are proposals.

## Built

The owner took C, with E beside it (2026-12-16): C hands the width to the type, and E keeps the
padding after it sound for a table that answers narrower than the field.  E was found re-measuring
the premises: a 10-wide, 3-line table in `{t:>40}` moved only its first line, on both backends,
as Python and Rust do too — so "padding after is a no-op" held only for a type that fills every
line to the width.

| Rule | What holds now | Guard (suite) |
|---|---|---|
| `(F-Spec)` | `operator to_text(self, spec: text, width: integer)` receives the hole's width — digits, or an integer variable in scope (a local or a capture), `0` for none; the language still pads.  A nested value and `x as text` get `""` and `0`.  A generic instance hands the spec and width on (`f05` fixed). | `F-Spec/a-types-own-to-text-receives-the-holes-width.loft` |
| `(F-Spec-Block)` | a text of more than one line pads as a block: as wide as its widest line, placed by the alignment, every line filled to the field | `F-Spec-Block/a-multi-line-text-pads-as-a-block.loft` |
| `(F-Spec-One)` | a type has one `operator to_text`; a second is refused (`f06`) | `F-Spec-One/a-type-has-one-operator-to-text.loft` |
| `(F-Spec-Radix)` | `.P` on a text cuts its rendering to P characters, then the width pads | `F-Spec/a-precision-cuts-a-text.loft` |

Two things the build changed on the way: the scratch rendering that pads a record with no padded
op of its own zeroed the width before the call, so a type with its own `to_text` no longer takes
it (its text append pads); and a hole on a type variable keeps its spec as written, which the
instance reads when the concrete type owns its spec.  The self-hosted front end mirrors each
change; its two instance resolvers share one reading (`instance_spec`).

Left, and not C27's:

- **The self-hosted VM renders a nested record by its fields**, not by its own `to_text`, for
  every shape (`[{n:1}]` where Rust prints `[<1:>]`) — the `(F-Mode)` display walk, older than
  this change.
- **A column width is not a character count**: `{"漢字":6}` pads by code points (2) though the
  text takes 4 columns, and a combining accent counts 1 where it takes 0 (Python and Rust count
  the same way).  A `display_width(text)` needs a Unicode width table, and a terminal width a
  platform call; where they live (the standard library or a text library) is the owner's call.
