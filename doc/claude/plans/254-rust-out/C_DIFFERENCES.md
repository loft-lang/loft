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

1. **Other hidden variables** (`__ref`, `_elm`, `__vdb`, `__ret_tail`, `__lift`, `__disp`,
   `__work`): one side makes one more.  11 programs, several causes.  Smallest:
   `872-vector-return-into-struct-literal-field`, where `n_world_set_dressing` has `__ret` in
   Rust and `__p154_rhs` in loft in loft.
2. **A default argument that calls a method**: `calls_undeclared` in
   `selfhost/src/el_def_fields.loft` does not know methods.  `tests/docs/06-function.loft`,
   `tests/docs/08-struct.loft`.
3. **Dispatch on an enum with a text answer** (`__dyn_` functions): Rust passes one text buffer
   more (`__tret`).  `a-total-case-covers-every-pair` (attic).
4. **An index or a field read written another way**: `loft_field` and `loft_vec_get` against
   `loft_get_int` and `loft_vec_get_at`.  `2660-a-callers-borrow-list-is-the-final-passs`.
5. **A removal through a field** reads the element once more before it removes it.
   `a-disturbance-ends-every-place-a-view-can-name`,
   `n_test_a_removal_through_a_field_is_a_disturbance`.
6. **`d += e + [len(d)]` on a return buffer**: one nested "Append Vector" block, where Rust has a
   `___trail_tmp` and two appends.
7. **The `--ship` tier**: loft in loft does not have it.  Rust's is
   `src/parser/ship_assertions.rs` with its four switches.  The switch needs it (S2b).

## The table of type names

8. Rust's table ends with names loft in loft lacks (`short<0,true>`, `vector<short<0,true>>`):
   11 programs, 8 of them the same once it is gone.  Rust's compile to bytecode, which runs
   before `--emit-c`, may add them (`src/state/codegen.rs`, vector types); not proved.  Smallest:
   `2576-a-tuple-member-built-from-a-literal-is-freed-once`.  Belongs with the type numbers of
   @PLN253.

## Differences that cost speed

9. **A constant vector answered by a function**: Rust keeps it as a constant store, loft in loft
   builds it on every call.  I-For cell `1695`, `tests/scripts/148`.
10. **`inline` on different functions**: `1248b` has it only in loft in loft,
    `a-view-of-a-parameter-is-answered-as-its-borrow` only in Rust.

## The same answer by another text

Run compiled by loft in loft, under the address sanitizer, with the count of double frees and
the check for stores left: the same values as Rust's, and nothing reported.  The text still has
to become the same.

11. A temporary fewer held during a call: `a-text-block-whose-tail-is-its-own-local-releases-it`.
    Loft in loft lets the callee write straight into the buffer.
12. The return buffer emptied with its length set to 0, not with `loft_vec_clear`:
    `a-rebind-from-a-call-taking-the-same-local`.
13. A remove loop without `_walk_next` and `_walk_own_at`:
    `a-disturbance-ends-every-place-a-view-can-name`,
    `n_test_a_remove_loop_over_a_group_member_terminates`.  Not tried: nested walks, `rev`, the
    removal of another element than the current one.

## Refused by loft in loft

14. Two calls of one `S?` parameter in one function, one with a call's result and one with an
    element: `cgen` says "a reference expected, a Void found".  Either call alone is written.
    `1993-a-nullable-record-parameter-crosses-as-its-fields` (N-Road); smallest:

```loft
struct S { a: integer }
fn g(n: integer) -> S { S { a: n } }
fn q5(p: S?) -> integer { if p == null { -5 } else { p.a ?? -9 } }
fn main() { v: vector<S> = [S { a: 7 }]; a = q5(g(5)); b = q5(v[9]); println("{a} {b}"); }
```
