# Programs for a function on a circle of calls

One small program for each situation where a compiler that does not walk a circle has to assume something
([function-rows.md](../../function-rows.md)).  Each answers today what its header says, so a design that
changes an answer shows at once.

```bash
python3 check.py path/to/loft      # every program on both backends, some seconds
```

`EXPECT` is the answer the rules give, `REFUSED` a part of the message, `TODAY` a known wrong answer.
A new case is one more file; the runner finds it.

| Program | What it asks | Answer |
|---|---|---|
| `capture-write-circle-harmless` | A match capture is written after a call into a circle that moves nothing: the write reaches the list. | `2 11` |
| `capture-write-circle-may-overwrite` | THE TRAP for a capture: the circle may overwrite the element, so the write is lost. | `2 1` |
| `circle-over-two-files` | The circle runs over two files: a file built alone and the whole build have to take the same assumption, and an edit of one file can change what holds for the other. | `4 11 12` |
| `link-held-circle-may-grow` | The same link, and the circle may grow the list: refused. | refused |
| `link-held-circle-writes-a-field` | A link into a list is held over a call into a circle that only writes a field. Nothing moves the list. | `2 4` |
| `link-held-inside-the-circle` | The function that holds the link is on the circle itself. `const` on `back` is no way out: `walk` writes. | `7` |
| `link-taken-after-the-call` | The way out for the case above: take the link after the call. | `7` |
| `loop-read-circle-may-replace` | THE TRAP for a read: the circle may replace the list, so the loop variable shows the value from before the call. | `1 2 5` |
| `loop-read-circle-writes` | The loop variable is read after the circle wrote its element: it shows the new value. | `3 2 5` |
| `loop-write-circle-harmless` | A loop variable is written after a call into a circle that moves nothing: the write reaches the list. | `4 11 12` |
| `loop-write-circle-may-grow` | The circle may grow the list: the write still reaches it. | `4 11 12` |
| `loop-write-circle-may-remove` | The circle may remove an element: the write still reaches the list. | `4 11 12` |
| `loop-write-circle-may-replace` | THE TRAP. The circle may replace the whole list, so the loop variable is a copy and the write is lost. Assumed without a cause, this changes the answer of the case above it. | `4 1 2` |
| `node-link` | Loft in loft's shape, form 1: a part of a tree answered as a link through a circle. | `9 9` |
| `node-table` | Loft in loft's shape, form 2: all nodes in one list, children named by number. The list grows inside the circle. | `10 20 9` |
| `par-worker-const` | The same worker with `const`: the promise each function keeps by itself. | `3` |
| `par-worker-plain` | A `par` worker on a circle that only reads. | `3` |
| `return-holds-a-closure` | A record that holds a closure answered through a circle. | `6 7` |
| `return-hooked-made-in-the-circle` | A record with a drop hook made inside a circle is handed over, never copied: one release. | `8 d8` |
| `return-hooked-parameter` | A parameter with a drop hook answered through a circle: refused, as it is without a circle. | refused |
| `return-is-a-copy` | A parameter answered through a circle is a copy to the caller, as it is without a circle. | `1 50` |
| `return-link-through-a-circle` | `-> &R` stays a link through a circle: no copy. | `8 8` |
| `list-through-a-self-call` | A list of a parameter answered through a self-call (loft#3656). | `2 2 1` |
| `list-through-a-circle` | The same through two functions. | `2 2 1` |
| `buffer-list-made-in-the-circle` | Each round adds to the list it got back. | `0,1,2,3, 0,1,` |
| `buffer-text-made-in-the-circle` | A text built around the answer of the circle. | `(3[2(1[0]1)2]3) [1(0)1]` |
| `parameter-bound-anew-in-the-circle` | The circle binds its `&` parameter to another record. | `5 1` |
| `parameter-dead-after-the-circle` | A local whose last use is a call into a circle that stores it. | `2 1 2` |
| `stored-in-a-parameter-by-the-circle` | The circle stores one parameter in the other: a copy. | `4 9` |
| `function-value-on-the-circle` | The circle goes through a function value. | `3 1` |
| `generic-on-the-circle` | Two generic functions on a circle; it stops the compiler for a text today (loft#3658). | `7 x` |
| `loop-hands-its-element-to-the-circle` | The usual walk over a tree: each element is handed to the circle, which writes it and keeps a reference. | `11 12 2` |
| `compound-in-a-worker` | A `par` worker on a circle that writes only its own values. | `10` |

## The circle over two files, edited

`python3 edit_two_files.py path/to/loft` edits one of the two files and compares the build that uses the kept units with a whole
build.  Two of the edits open and close the circle.  The third lets `back` replace the list, and the program answers `4 1 2` from then on:
an edit in one file turns the walk in another into a copy.  The per-file build refuses that program today ("a written place whose list a
function of another file moves") and builds it whole; the script says so.

## What the circle rule will answer

Written before the rule is built: inside a circle a parameter that is not `const` counts as changed in every way.  Where that would
change a value the program is refused.  The programs not named here keep their answer.

| Program | Today | Under the rule |
|---|---|---|
| `loop-write-circle-harmless`, `-may-grow`, `-may-remove`, `-may-replace` | a value | refused: the loop variable is written after the call |
| `loop-read-circle-writes`, `loop-read-circle-may-replace` | a value | refused: the loop variable is read after the call |
| `capture-write-circle-harmless`, `-may-overwrite` | a value | refused: the capture is written after the call |
| `circle-over-two-files` | a value | refused, in the file alone and in the whole build |
| `link-held-circle-writes-a-field`, `link-held-inside-the-circle` | a value | refused: a link is held over the call |
| `node-table` | `10 20 9` | refused: `b` of `Add { a, b }` is read after `again(t, a)`, a call back into the circle.  Loft in loft is written in this shape |
| `par-worker-plain` | `3` | refused: `const` is the way out, `par-worker-const` |

Each of these is a program that is right today and is lost, so each is counted over the suite, the libraries and the elaborator before
the rule goes in.
