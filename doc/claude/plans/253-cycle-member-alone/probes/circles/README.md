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
