# C18 step 5c — link-word element probes

Each `elem-*.loft` prints lines worked out by hand in the `.expect` beside it.  Run on both
backends and compare the first lines (`basic` also prints the whole vector last):

    for f in elem-*.loft; do for m in --interpret --native; do
      loft $m $f | head -$(wc -l < ${f%.loft}.expect) | diff -q ${f%.loft}.expect - ; done; done

- `elem-basic` — literal with `null`, index fill / `null` / whole write, `+=`, a copy, a field
  of an element, formatting.
- `elem-cross` — a holder's field vector, `vector<Tree>` into `vector<Tree?>`, `remove`, a
  slice, a comprehension, a writable `-> &Tree?` of an element, a nested `vector<Forest?>`,
  a holder copy.
- `elem-ret` — a writable `-> &Tree?` handing back its `&Tree?` parameter, one choosing between
  a field and an element, and the same through a function value.
