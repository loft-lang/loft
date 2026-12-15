# @PLN91 — handoff, 2026-12-14: lil's debug output equal to Rust's

The task: **make lil's pass-1 (then pass-2) state trace equal Rust's**, fixing the real
differences the traces show.  Port Rust's behaviour, but do NOT mirror a Rust deviation from the
formal rules: report it (to the owner and the tester) instead.

## State — START HERE

- **Code:** branch `tuxedo-loft2`, tip = the commit adding this handoff (on 315e569646).  It is worked in the detached worktree
  `~/workspace/loft2-selfhost` and published fast-forward only:
  `git fetch -q origin tuxedo-loft2 && git merge-base --is-ancestor origin/tuxedo-loft2 HEAD && git push -q origin HEAD:tuxedo-loft2`.
  A force-push needs the owner's explicit OK each time.
- **Suite:** `~/workspace/loft-suite2`, branch `tuxedo-loft2`; push it before the code.
- **Join:** the merger took `7073ab6881` into `tuxedo-pr2901-next` (2d822f2ec9).  Send it only
  fixes for what that cut carries; later work waits for the next join.
- **Measured at the tip** (release `target/release/loft` of the worktree):
  - corpus pass 1: 37333 of 38816 function rows agree; 2078 of 2839 programs agree
    (235 refused, 477 differ, 49 unaligned);
  - `lil_check`: 2523 of 3027 pass both halves, 0 unexpected, 504 known failing.
  The corpus row and program counts are the comparison baseline for the next change: a change
  must fix rows and lose none (`cmp.py` below), and move no program verdict.
- **Owed by this work, yours to do (owner):** `selfhost/src/el_ex_null.loft` (5015 lines) and
  `el_ex_object.loft` (5006) passed the 5000-line ceiling (`5b3c456adf`, `19b8b5f422`), so
  `doc_hygiene::no_loft_source_file_passes_the_ceiling` is red.  Split each into parts of at
  most 2500 lines, a pure move in its own commit (the `split-file` skill), when no other edit
  to them is in flight.

## The loop, per change

1. Pick a class from the classifier (below); take its smallest program.
2. Trace both sides, on a probe of a few lines that crosses the class's axes:
   - Rust: `LOFT_NO_CACHE=1 LOFT_STATE_TRACE=1 target/release/loft p.loft` — without
     `LOFT_NO_CACHE` a second run is served from the parse cache and prints no trace;
   - lil: build once with `gate_one_keep.py` (below) into a directory `kk`, then
     `cd kk && LOFT_STATE_TRACE=1 ./elab p.store p.loft std.store`.
   Lines: `state 1|2 L:C fn-end n_f ret=…`, `… var N name=type[deps]`, `stmt`, `stmt-end value=…`.
3. Find the lil site with a **usage sentinel**, not by reading: a python script inserts
   `if len(env_variable("LOFT_DBG_ELM")) > 0 { eprintln("DBG… file:line"); }` before the candidate
   writes (e.g. every `definitions[..].returned = `), run with `LOFT_DBG_ELM=1`, then remove with
   `sed -i '/LOFT_DBG_ELM/d' selfhost/src/*.loft` and confirm `git status` is clean of it.
4. Read the Rust counterpart; port its RULE, not the one instance.
5. One program: `LOFT_ELAB_PASS1=out.txt LOFT_SUITE_DIR=~/workspace/loft-suite2 python3
   selfhost/front/elab_gate.py --loft $PWD/target/release/loft --pass1 --show 0 p.loft…`
   (`--show 3` prints the second-pass DIFFER details).
6. The corpus (20–30 min, rc=1 is normal; `loft_vm`/`loft_opt` flip refused/differ by budget):
   `TMPDIR=$D LOFT_ELAB_PASS1=$D/pass1.txt LOFT_ELAB_VERDICTS=$D/verdicts.txt
   LOFT_ELAB_FN_VERDICTS=$D/fn_verdicts.txt LOFT_SUITE_DIR=… python3 selfhost/front/elab_gate.py
   --loft … --pass1 --show 0`, then `cmp.py old/pass1.txt new/pass1.txt` and the verdict join
   `join -t$'\t' -j2 <(cut -f1,2 old/verdicts.txt|sort -t$'\t' -k2) <(cut -f1,2 new/verdicts.txt|sort -t$'\t' -k2) | awk -F'\t' '$2!=$3'`
   (want: nothing).
7. `LOFT_SUITE_DIR=… python3 selfhost/bench/lil_check.py --loft … --no-verdict-cache`
   (17–30 min): 0 unexpected.  Then one commit per fix, fast-forward push.

One heavy job at a time: no source edit and no lil build while a corpus run or `lil_check` runs —
prepare the next patch as a python script and apply it afterwards.

## The helpers (they lived in a scratchpad; copy them out)

`gate_one_keep.py GATE KEEPDIR <gate args…>` — runs the gate and keeps its lil build
(`elab`, `p.store`, `std.store` and their `.dschema`) in KEEPDIR:

```python
import os, sys
p = os.path.abspath(sys.argv[1]); keep = sys.argv[2]
src = open(p, encoding="utf-8").read()
a = '''        m = subprocess.run([elab, img, path, std], env='''
assert src.count(a) == 1
src = src.replace(a, f'''        import shutil; shutil.copy(img, os.path.join({keep!r}, "p.store")); shutil.copy(img + ".dschema", os.path.join({keep!r}, "p.store.dschema")); shutil.copy(std, os.path.join({keep!r}, "std.store")); shutil.copy(std + ".dschema", os.path.join({keep!r}, "std.store.dschema")); shutil.copy(elab, os.path.join({keep!r}, "elab"))
''' + a)
sys.argv = [p] + sys.argv[3:]
exec(compile(src, p, "exec"), {"__name__": "__main__", "__file__": p})
```

`cmp.py OLD NEW` — function rows fixed and lost between two `LOFT_ELAB_PASS1` files:

```python
import sys
def load(p):
    d={}; first={}
    for l in open(p):
        f=l.rstrip('\n').split('\t')
        if f[0] in('pass1-agree','pass1-differ'): d[f[1]]=f[0]; first[f[1]]=f[2:4]
    return d,first
(a,_),(b,fb)=load(sys.argv[1]),load(sys.argv[2])
both=set(a)&set(b)
fixed=[k for k in both if a[k]=='pass1-differ' and b[k]=='pass1-agree']
lost=[k for k in both if a[k]=='pass1-agree' and b[k]=='pass1-differ']
print(len(a),len(b),len(both),'fixed',len(fixed),'lost',len(lost))
for k in lost[:12]: print('LOST',k,'|',fb[k][0][:110],'|',fb[k][1][:110])
```

The classifier groups `pass1-differ` rows by the shape of their first differing line (Rust's
column 3 against lil's column 4; columns 5–6 when present): a missing line, two `stmt-end`
values, a `var`/`fn-end var` pair (another variable, another base type, deps on one side only,
the same deps in another order) or a `ret=` pair.  It is a 40-line script; rewrite it to that
description; a `-v` switch that prints one example row per class pays for itself.

## What this session fixed (each a commit on `tuxedo-loft2`)

| Commit | Fix | Rows |
|---|---|---|
| b96663c261 | a nullable vector literal's element temp is the `Some` variant (`unique_elm_var`) | +26 |
| 7073ab6881 | a generic template's body tail is not promoted onto its buffer (`generic_promote_ok`) | +41 |
| aa375344a3 | a projected tail of a parameter (`h[0]`, `g.rows[0]`, `v[i]`) merges the parameter on pass 1 (`classify_ret_promotion` → `MergeAttr`) | +14 |
| f2befd2bed | a hoisted default (`__dflt_…`) takes no pass-1 buffer (Rust's `default_value_fn` reserves none; `reserve_late_return_buffers` gives one between the passes) and traces no statement point | +58 with the next |
| 315e569646 | an empty `[]` body tail under a vector result is read into its own `_vec_N` on pass 1, where it stands (`parse_vector` under `self.expected`) | (above) |

## The open classes, largest first (corpus at the tip)

1. **255 `var`: Rust has deps, lil none.**  Two kinds:
   - **~190 in plain functions and ~60 in lambdas name a real variable** lil's state lacks (e.g.
     `bv = yv ?? …` reads `["yv"]` in Rust, `ref(Qh)["x"]`, `ref(In)["k"]`).  These are lil's
     to port; not looked at yet.
   - **68 lambda captures read `["??"]`: a Rust defect, reported to the tester (2026-12-14).**  A
     capture copies the enclosing function's variable type with its dep NUMBERS unrenumbered:
     `main`'s `e` is `text["_vector_1"]` (main's var 3), and the lambda's capture `e` reads dep 3,
     which in the lambda is another variable (`text["a3"]` with eleven locals) or out of range
     (`["??"]`).  Pass 2 clears it by the function's end.  **Fixed in Rust by the tester**
     (`14b4f568bc` on `tuxedo-performance`, not yet on this branch): a capture carries NO deps,
     as lil's `el_ex_closure::first_pass_record` already builds it (`without_deps`), so lil has
     nothing to change.  Once that commit is joined, the 68 rows read `e + text` on both
     passes; `LOFT_NO_CAPTURE_DEP_STRIP=1` brings the old numbers back; guard
     `tests/state_trace.rs::a_capture_borrows_no_local_of_the_lambda`.
   - Not a defect: a lambda's FINAL return shown `["??"]` in the gate's oracle dump
     (`fn() -> vector<integer> { [] }`) is most likely the one-buffer marker
     (`Deps::pointer_marker`, `data.rs`), which lil does not set there — lil's to port.
2. **64 `var`: the same deps in another order.**  Not looked at.
3. **58 + 46 `stmt-end`: `rewritten` (Rust) against `ref(S)?` / `ref(S)` (lil).**  A struct literal
   statement in Rust's first pass answers `Rewritten(...)` (built in place); lil answers the plain
   record.  `el_ex_assign.loft` already spells this for a bare `SStructLit` statement (`lit_stmt`);
   these rows are the other positions (nullable records, arms).
4. **47 `stmt-end`: `vector<…>` (Rust) against `unknown(0)` (lil)** — an empty `[]`.  Rust's
   `parse_vector` builds a real `_vec_N` for `[]` whenever `self.expected` names an element and
   returns `unknown(0)` only when nothing is expected (`vectors.rs` `parse_vector_inner`, the
   `peek_token("]")` branch).  lil threads its counterpart, `vars.expect`/`vars.expect_node`, at
   specific sites only.  The body tail is done (315e569646); left: `if` arms
   (`if c { [n] } else { [] }`, `if k == 0 { [] } else { null }`), declared binds
   (`v: vector<integer> = if u == null { [] } else { [u!] }`), struct-literal fields.  Port it
   at the sites where Rust sets `self.expected` (`grep -n 'self.expected = ' src/parser/*.rs`).
5. **42 `fn-end ret` differs.**  Left in it: a parameter merge for other tail shapes
   (`["self"]`, `["ks"]`, `["xs"]`, `["s"]`, `["p"]`, `ref(R)["h"]`: the projected-tail merge in
   `el_ex_deliver::arm_delivery` covers only a non-arm tail whose type's deps are all visible
   parameters — find what shape these are); `__retbuf` named on one side only (5 + 2 + 2 + 2
   rows, both directions); an attribute ORDER (`attrs=0:v,1:r` against `1:r,0:v`).
6. **36 `missing-rust`: a `var … __retbuf` line lil prints and Rust does not.**  Check each
   against Rust's signature gate (`definitions.rs` near "the unconditional heap-return buffer":
   no buffer for `#rust` ops, `returned_ref`, a template whose return shape depends on its type
   variable, lambdas) and against `reserve_late_return_buffers` (`passes.rs`).
7. Known single cases: `s7` (update); `upd_comp` pass 2 (Rust `__ref_p2_1`, lil `__vdb_1`);
   `n_more` (a generic's `_vec_1` lacks Rust's `["b"]`).

## Traps met here

- A pass-1 change can move pass 2: keep each fix behind `e.first_pass` unless Rust's rule is
  pass-free, and check `--show 3` on the probe.
- `place_root(r)` over-reaches: narrowing a borrow to "a local record" needs `r` to be an
  `NdVar` (R-InPlaceLiteral `n_m6` went unaligned otherwise).
- A retype must not overwrite a generic's `ref(T#4)` element: guard on a bare `ref(0)` temp.
- Helpers already exist more often than not: `el_ex_literal::variant_literal_def`,
  `el_ex_object::unique_elm_type`, `el_ex_base::type_def_nr`, `el_types::keyed_elem`,
  `el::variant_of(e, d, "Some")`, `el_ex_base::calls`.
