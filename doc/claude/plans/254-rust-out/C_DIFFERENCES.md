# Where loft in loft writes other C than Rust

The goal is the same C, byte for byte, from the Rust compiler and from loft in loft, for a
whole program and for a file compiled alone, in every form ([README § The switch](README.md)).
The order they are taken in is [PORT_WORK.md](PORT_WORK.md).  This page holds the causes still open.  Remove a cause in the commit that ends it.

**State:** of 89 programs of the corpus 55 are the same, 31 differ and 3 are written by one side
only; of 3550 functions 3428 are the same.  Form `emit-c`, sources 7cac6b8cb6.

See one difference, with the step it comes from:

```bash
scripts/emit_compare.py --out DIR PROG.loft     # DIR/<nr>-<program>.diff and DIR/functions.tsv
scripts/emit_compare.py --out DIR --sample 60   # a spread over the corpus
```

A cell named by its rule is in the language suite (`rules/` or `attic/`).

## The elaborator and the port

1. **Other hidden variables** (`__disp`): `2929-a-closure-a-branch-may-share-is-borrowed-by-the-records-that-stay`,
   where Rust makes one `__disp` more (`scope_capture_builds.loft`);
   and `cgen`'s `-> const &T?` positional reader twins (`#2714`) on
   `tests/scripts/a-decoded-value-is-read-at-its-position.loft`.

2. **One `__ref_N` more in loft in loft**: a buffer that nothing builds in, released on every
   exit.  It stays where a `match` arm answers a call the function binds to a name, beside a tail
   call that is a jump:

   ```loft
   enum S { Dot { a: integer }, Box { w: integer } }
   fn f(i: integer, k: integer) -> S {
     match i { 0 => { if k == 5 { w = f(0, 3); return w; } Box { w: k } }, _ => f(i - 1, k) }
   }
   fn main() { r = f(2, 5); println("{r}"); }
   ```

3. **A boxed tuple answered by a name is refused** by loft in loft ("a boxed tuple answered by
   something other than a tuple literal: an owned local"); Rust compiles it.  Beside an earlier
   `return` of another name it is the same refusal:

   ```loft
   fn mk(k: integer) -> (integer, text) { (k, "t{k}") }
   fn f(k: integer) -> (integer, text) { w = mk(k); w }
   fn main() { r = f(5); println("{r.0} {r.1}"); }
   ```

## The table of type names

8. Rust's table ends with names loft in loft lacks (`short<0,true>`, `vector<short<0,true>>`):
   11 programs, 8 of them the same once it is gone.  Rust's compile to bytecode, which runs
   before `--emit-c`, may add them (`src/state/codegen.rs`, vector types); not proved.  Smallest:
   `2576-a-tuple-member-built-from-a-literal-is-freed-once`.  Belongs with the type numbers of
   @PLN253.

12. The same types under other numbers: the variants of a struct enum and the vectors over it
    (`a-walk-over-a-payload-a-record-returning-match-handed-down-keeps-its-vector`), the instance
    of a generic record (`a-generic-walk-copies-at-the-replace-as-its-concrete-twin-does`).
    Belongs with the type numbers of @PLN253.

## The words of a constant

14. Every constant that is written as words (`loft_cwords_<NAME>`), which is no C text but the
    image of its store.  Rust's main record is four words long (`Stores::database_defined`,
    `src/const_literal.rs`), loft in loft's two (`crt::constant_database`), so each record behind
    it has a number 2 lower and the free block a size 2 larger; and Rust leaves the first word 0,
    where loft in loft has the store's signature.  The values are the same.  Smallest:
    `NUMS = [3, 4];` read in a loop.

## Differences that cost speed

9. **A constant vector answered by a function**: Rust keeps it as a constant store, loft in loft
   builds it on every call.  I-For cell `1695`, `tests/scripts/148`.  The compact layout of its
   records follows from it, which only loft in loft writes then.
10. **`inline` on different functions**: `1248b` has it only in loft in loft,
    `a-view-of-a-parameter-is-answered-as-its-borrow` only in Rust.
11. **A copy of the item of a walk that a callee's `&` reset replaces**, over a hash, a spatial or a
    trie: only in Rust, and nothing needs it — the walk holds the collection it started with, and
    the values are right without it.  `a-walk-keeps-the-collection-it-started-with`.

15. **A second body `n_f_hs` for a function that answers its own call's record**: Rust splits the
    function in one that makes the store and one that only fills it
    (`src/host_result.rs`, `split_store_body`); loft in loft keeps the one body, which asks the
    buffer's kind at run time (`selfhost/src/scope_host_result.loft`).  With
    `LOFT_NO_HOST_RESULT_STATIC=1` Rust writes the one body too, and the C is the same:

    ```loft
    struct S { w: integer }
    fn f(k: integer) -> S { if k == 5 { w = f(3); return w; } S { w: k } }
    fn main() { r = f(5); println("{r}"); }
    ```

## The same answer by another text

Run compiled by loft in loft, under the address sanitizer, with the count of double frees and
the check for stores left: the same values as Rust's, and nothing reported.  The text still has
to become the same.

13. A remove loop without `_walk_next` and `_walk_own_at`:
    `a-disturbance-ends-every-place-a-view-can-name`,
    `n_test_a_remove_loop_over_a_group_member_terminates` (`el_walk_places.loft`, waiting on
    `loft#3021`).  Not tried: nested walks, `rev`, the removal of another element than the
    current one.

## The same message in another place

14. The C is not concerned; the reports are.  Three refusals stand at another column: `/ b?`, a
    write of `f#offset` or of a loop word, and a read size that is no type.  Loft in loft points
    at the start of the expression, Rust after it.  And a `File` parameter whose only use is a
    refused `f#offset = …` is also reported `never-read` by loft in loft: the refused statement
    leaves no code, and nothing counts its name as read (`el_diag.loft`, `check_fn_used_and_const`).
    A loop variable read only through its attribute (`for c in s { c#index }`) is reported
    `never-read` in the same way.  `char-slice-byte-bound` points at the start of the call in
    loft in loft and at its closing parenthesis in Rust, on the same line; a missing comma of a
    `match` is reported at the next arm in loft in loft and after the arm before it in Rust.
