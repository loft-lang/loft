<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend switches: branches, locals and counted loops

The switches that turn off a rewrite of a branch, of a local or of a counted loop, on the
interpreter and `--native` alike.  The conventions every entry follows — the switch as the
first bisect step, the falsifiers that apply, why agreement between the backends proves
nothing here — are in [BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md), which holds the
other lowering switches.

**A value branch of calls witnesses every arm's buffer (@PLN157 § V-af, BOTH backends,
parse time):** `v = if c { mk(i) } else { mk2(i) }` in a loop binds `v` to whichever arm's
hidden return buffer ran, so every arm's buffer is `v`'s witness — the buffers are
allocated once per activation and `v`'s per-iteration free declines against each.
**`LOFT_NO_JOIN_BUFFER_WITNESS=1`** restores the unpaired form and is the first bisect step
for a leak, a double free or a stale record out of a loop that binds a record from a branch
of calls; `LOFT_STRICT_STORES=1` and `LOFT_POISON=1` are the falsifiers.  It is also a CURE's
switch: where the local is rebound to a checked answer in a loop (`x = f()!`), or a `match` or
`??` arm answers a temp, the unpaired form frees one store twice, so a program with such a shape
declares it (`@catches:`).  Where an arm's
answer needs a temp of its own (a call answering a borrow, which the bind copies), `v`
borrows that temp and the temp releases it (`@FR-O-Complete`, `Scopes::lift_join_arm_tails`);
**`LOFT_NO_CALL_ARM_HOLDERS=1`** leaves `v` owning it too — a re-free per evaluation.
A literal built in a buffer the local adopts is freed only where the local moved off it
(`OpFreeRefIfDistinct(buffer, local)`, ahead of the local's own free, `@FR-O-Buffer`);
**`LOFT_NO_LITERAL_BUFFER_PAIR=1`** keeps both plain frees — a re-free per evaluation.
Where such a local is one answer of a join return (`if r != null { r! } else { node }`), the
temps it views and the buffers guarded against it are released unless they hold the value
returned (`@FR-O-Complete`, loft#2671); **`LOFT_NO_JOIN_RETURN_BACKINGS=1`** keeps them, keyed <!-- doc-lint: ok -->
on the local — a leak on the run answering the other arm, a double free where an always-fresh
arm's buffer is the answer.  Guards `loft-suite/rules/ownership/O-Complete/`.
A `??` tail (`palt(p) ?? p`) whose temp pass 1 renamed onto the return buffer is copied into
that buffer only where the joined value is a different store (`@FR-F-Ret`, loft#2673): <!-- doc-lint: ok -->
**`LOFT_NO_SELF_COPY_GUARD=1`** copies it onto itself — the re-mint clears the record first,
so the call's answer comes back zeroed.  That temp's rebind leaves the store the caller handed
in to the rebind's entry-witnessed free (`@FR-O-Buffer`); **`LOFT_NO_NCC_ENTRY_GUARD=1`** frees
it plainly, and the caller frees it a second time.  Guards `loft-suite/rules/calls/F-Ret/`.
A call that hands its literal argument back (`x = id(P { … })`) delivers that construction to
the binding, which adopts its store at a first bind as at a rebind (`@FR-O-Move`, loft#2674); <!-- doc-lint: ok -->
**`LOFT_NO_DELIVERED_FIRST_ADOPT=1`** copies at the first bind while the literal's buffer stays
paired with the binding — one leaked record per first bind.  Only a callee whose EVERY return
hands the parameter back delivers it; **`LOFT_NO_DELIVERED_EVERY_RETURN=1`** reads the tail
alone, so a rebind from `if p.v > 3 { return P { … }; } p` adopts plainly and the run answering
the fresh record leaves the literal to nobody.  Guards `loft-suite/rules/ownership/O-Move/`.
Where that binding is a WITNESSED local (another bind mixes its ownership: `x = alt(x) ?? x`),
its owner witness takes the delivered store, so the store moves and the literal's buffer is
reset to null behind the bind (`@FR-O-Witness`, loft#2689); <!-- doc-lint: ok -->
**`LOFT_NO_WITNESS_DELIVERED_MOVE=1`** leaves the buffer its exit free, and the buffer and the
witness both release the literal's store.  Guards `loft-suite/rules/ownership/O-Witness/2689-…`.
The delivered-literal move counts the binds of a local's FIRST BINDING, not of its name (`@FR-O-Buffer`,
`(B-Scope)`, loft#2688): a bind after that binding's block ended starts another binding <!-- doc-lint: ok -->
(`for … { x = P { … }; }  x = id(p)`), so the loop's literal is bound once and keeps the
pairing; **`LOFT_NO_MOVE_PER_BINDING=1`** counts every bind of the name again, the store moves
into the loop's binding, which the later bind typed as a view, and each pass's record leaks.
Guards `loft-suite/rules/ownership/O-Buffer/2688-…`.
An owning local assigned more than once that adopted a literal's store releases it on every
path, so the literal's buffer takes no exit free (`@FR-H-FreeTwice`), also where the exit
RETURNS that local — `x = id(P { … }); x = mk(…); alt(x) ?? x`, whose release is the return's
(`Scopes::pair_literal_buffers`); **`LOFT_NO_RETURNED_ADOPTER_DISARM=1`** keeps the buffer's
free guarded against the local, and after the rebind the two release the literal's store twice.
Guards `loft-suite/rules/ownership/O-Buffer/a-returned-adopter-of-a-delivered-literal-…`.
A renamed return buffer handed to a call as its buffer, where the call answers a LIFTED argument
whole (`x = id(mk(n))`), takes the lift's store, which moves: the lift is reset to null behind
the bind (`@FR-O-Move`, loft#2697); **`LOFT_NO_LIFT_DELIVERED_MOVE=1`** leaves the lift its exit <!-- doc-lint: ok -->
free, and after a rebind of the buffer both release the store.  Guards
`loft-suite/rules/ownership/O-Move/2697-…`.
A `??` bind whose every store a compiler temp holds (`x = alt(x) ?? P { … }`: the subject, the
default's work-ref) is recorded as a VIEW, not as the local's own (`@FR-O-Witness`, loft#2698); <!-- doc-lint: ok -->
**`LOFT_NO_TEMP_HELD_VIEW=1`** records it as owned, and a later bind of a view frees that store
as the displaced one while the temp frees it at exit.  Guards
`loft-suite/rules/ownership/O-Witness/2698-…`.
A local bound from a value join whose arms are constructions (`c: Node = if p { NdNull } else
{ NdVar { … } }`) remembers every arm's work-ref, and a later rebind to a view disarms them all
after it frees the record (`@FR-H-FreeTwice`, loft#2726); **`LOFT_NO_JOIN_BACKING_DISARM=1`** <!-- doc-lint: ok -->
remembers none, so the free is bare and the arm's work-ref frees the same store number again at
exit — by then, often, a store minted in between.  Guards
`loft-suite/rules/heap/H-FreeTwice/2726-…`.
A local declared `T?` and renamed onto the return buffer is a record source of a join return
and a candidate the early `return` of another store frees, as its dense twin is (`@FR-L-Null`,
loft#2727); **`LOFT_NO_NULLABLE_JOIN_SOURCE=1`** asks its type bare, so the run that hands out <!-- doc-lint: ok -->
another store leaves the one it minted owned by nobody.  Guards
`loft-suite/rules/ownership/O-Buffer/2727-…`.
The temp a `return` binds its value to while the frame's frees run (`__ret_N`) is released by no
scope's end, since the return hands it out on every path that writes it (`@FR-H-Free`, loft#3020, <!-- doc-lint: ok -->
`Scopes::returned_temp`); **`LOFT_NO_RETURN_TEMP_LEAVES=1`** sweeps it, so a match arm that goes on
beside a bare `return if c { E { .. } } else { null }` frees a slot nothing wrote: the interpreter
frees what an earlier value left there, and C reads null.  Guards
`loft-suite/rules/heap/H-Free/3020-…`.
A call to a generic given a nullable record VALUE (a field, an element read) binds its type
variable to `S?`, the author's spelling of the `__nullable<S>` storage (`@FR-L-Null`,
`@FR-G-Mono`, loft#2729, `Parser::resolve_type_var`); inside a collection's type the wrapper is <!-- doc-lint: ok -->
the element's own storage and stays bound, so an instance's `vector<T?>` is its twin's
`vector<__nullable<S>>`.  **`LOFT_NO_NULLABLE_WRAPPER_BIND=1`** binds the wrapper for a value
too, so the call's answer is a wrapper record the caller never releases, and a `T?` template
or a `Box<T>` built from it is refused.  Guards `loft-suite/rules/interfaces/G-Mono/2729-…`.
A short lambda that answers such an element answers the `S?` of its source (`@FR-N-Shape`,
`Data::slot_value_type`); **`LOFT_NO_LAMBDA_ANSWERS_VALUE=1`** makes it answer the wrapper, and
`map(n, |e| { e })` over a `vector<S?>` gives empty items or other data.
The default of a `??` is read through its tag as its value is;
**`LOFT_NO_COALESCE_DEFAULT_TAG=1`** reads the record alone, so an absent one is a record of zeroes.
A nullable element of a generic instance (`vector<Idx<Tag>?>`) is tagged as a plain struct's
is: the element rewrite reads an instance's origin off its template (`@FR-N-Shape`,
`Data::nullable_vector_elem`); **`LOFT_NO_INSTANCE_ELEM_ORIGIN=1`** reads the instance's own
source, the stdlib's, so the element stays dense and a stored `null` reads back present.
Guards `loft-suite/rules/types/N-Shape/a-nullable-element-of-a-generic-instance-holds-absence.loft`.
A local that outlives a loop pass, rebound in it from a `??` that reads it
(`for … { x = alt(x) ?? x }`), is witnessed, and on the run that takes the subject temp's store
the temp hands it to the witness and is reset (`@FR-O-Witness`, loft#2699); <!-- doc-lint: ok -->
**`LOFT_NO_NCC_WITNESS_HANDOVER=1`** leaves it the temp's, which frees it at its re-entry before
the next pass reads the local.  Guards `loft-suite/rules/ownership/O-Witness/2699-…`.
"Outlives the pass" is read from the shallowest bind before the rebind, not the first: a local
first bound in an earlier sibling loop and bound again before this one is witnessed too;
**`LOFT_NO_COALESCE_SHALLOW_BIND=1`** reads the first bind's depth, and that local reads a
released store.  Guards `loft-suite/rules/ownership/O-Witness/a-coalesce-rebind-in-a-loop-after-a-sibling-loops-bind-is-witnessed.loft`.
A vector local first bound inside an `if` is pre-inited at the `if` whatever its deps: its
null-init reads none (`@FR-B-Scope`, `scopes::branches::find_first_ref_vars`), where a later
`x = alt(x) ?? x` gives it a dep on a temp declared after the `if`;
**`LOFT_NO_VECTOR_PREINIT_ANY_DEP=1`** refuses it until its deps are in scope, so the local is
homed in the first arm and the binds after the `if` name a fresh variable no path bound.  Guards
`loft-suite/rules/binding/B-Scope/a-vector-first-bound-in-a-join-and-rebound-from-itself-is-one-local.loft`.
Every other store-backed local is pre-inited there whatever its deps too: a borrowed local's
null-init writes the null sentinel.  **`LOFT_NO_PREINIT_ANY_DEP=1`** holds it back until its deps
are in scope, so an `else if` arm writes the null of a match subject the end releases on every
path (`@FR-H-FreeNull`).  The static checker names it (`store-unwritten-free`).  Guards
`loft-suite/rules/heap/H-FreeNull/3313-a-subject-an-else-arm-binds-is-null-on-the-other-paths.loft`.
A capture's type inside a lambda keeps its shape and no deps: the enclosing function's dep
numbers name unrelated locals of the lambda (`@FR-L-CapScalar`, `@FR-L-CapHeap`;
`Parser::enter_capture_scope`).  **`LOFT_NO_CAPTURE_DEP_STRIP=1`** keeps them; no emitted
code reads them, so the switch shows only in `LOFT_STATE_TRACE`.  Guards
`tests/state_trace.rs::a_capture_borrows_no_local_of_the_lambda`.
A witnessed local bound from a value block that hands out a view (`x = match f(…) { V { c } =>
c, … }`, `x = if k { b.f } else { … }`) joins what each tail views into its deps, so the `match`
subject temp holding the call's answer lives as long as the local (`@FR-O-Witness`,
`scopes::witness::view_bind_bases`); **`LOFT_NO_WITNESS_BLOCK_VIEW_BASE=1`** joins only a bare
projection's base, and the subject is released at the block's end before the local is read.
Guards `loft-suite/rules/ownership/O-Witness/a-witnessed-locals-view-through-a-value-block-keeps-its-holder-alive.loft`.
Four more `??` and view switches, each the falsifier of its guard: **`LOFT_NO_NCC_ADVANCE_SUBJECT=1`**
lifts a `g#next` subject as a borrowed one (`@FR-G-Own`); **`LOFT_NO_NCC_BOUND_SCOPE=1`** keeps a
nested first bind's `??` temps at the function's end (`@FR-H-Drop`); **`LOFT_NO_NCC_TUPLE_VIEW=1`**
leaves a tuple subject's heap members owning; **`LOFT_NO_UNRESOLVED_PASS1_VIEW=1`** reads a pass-1
bind through an unresolved receiver as an owner, so a literal rebuilds in a viewed store
(`@FR-O-Borrow-Final`); **`LOFT_NO_UNRESOLVED_BIND=1`** lets pass 1 rename the return buffer
onto a local bound where it read a call to a function declared below, or a `match` over a value
it could not type, so pass 2 binds the buffer to a store the caller then reads after its end
(guards `loft-suite/rules/ownership/O-Borrow-Final/2912-…`).
A discarded call whose result owns a store is bound to a temporary the scope frees, also where
an argument was lifted ahead of it (`pick(q, [i, 2]);`, the `Insert` that lift makes arrives in
the statement's `Span`) (`@FR-O-Derived`, loft#2677); **`LOFT_NO_DROP_SPAN_PEEL=1`** leaves the <!-- doc-lint: ok -->
span in place, and the record the callee minted is owned by nobody, one per evaluation.
Guards `loft-suite/rules/ownership/O-Derived/`.
A whole write through a `&` record parameter is written INTO the record its link names, so the
caller's binding keeps its store (`@FR-F-ParamRef`, @C185); **`LOFT_NO_PARAM_WRITE_INTO=1`** swaps <!-- doc-lint: ok -->
the parameter's handle for the new record instead.
An element and its container handed to a call through a function value — a local holding a
function, a lambda, a function parameter, a closure capturing the container — are refused where
the call by name would be, and a value that may hold any function is taken to grow or remove
from every argument reaching a collection (`@FR-B-Ref-Reshape`, @C187);
**`LOFT_NO_FN_VALUE_RESHAPE=1`** reads a call by name only, so `g = spawn; g(v[1], v)` compiles <!-- doc-lint: ok -->
and the callee's write through the element is lost or lands on the next one.  Guards
`loft-suite/rules/binding/B-Ref-Reshape/an-element-handed-with-its-container-through-a-function-value-is-refused.loft`.
A function-value parameter whose every call hands it a named function, directly or forwarded,
answers with those functions' facts (`@FR-B-Ref-Reshape`, @C187); **`LOFT_NO_FN_PARAM_TARGETS=1`** <!-- doc-lint: ok -->
reads it as one that may hold any, so a walk handed only readers refuses the element and
container it is handed beside them.  `LOFT_TRACE_FN_PARAM_TARGETS=1` prints each parameter's
answer, or why it may hold any.  Guards `loft-suite/rules/binding/B-Ref-Reshape/a-function-parameter-*`.
A match capture taken out of another capture, or bound by a nested sub-pattern, is a view of
the subject's place (`@FR-P-Cap-View`), so a whole write of the subject from it copies it first;
**`LOFT_NO_NESTED_CAPTURE_VIEW=1`** leaves such a capture naming no place, and `b.e = inner` <!-- doc-lint: ok -->
copies the record the write has just released (`null`).  Guards
`loft-suite/rules/binding/P-Cap-View/a-capture-nested-in-a-capture-is-a-view-of-the-subjects-place.loft`.
A statement that discards a fresh value whose type owns a droppable — `make(1);`, `D { n: 3 };`,
an `if`, `match` or `??` choosing between fresh values — binds it to a hidden local in a block of
its own, so its hook runs at the end of that statement (`@FR-H-Drop`);
**`LOFT_NO_DISCARD_SCOPE=1`** keeps the plain `drop`: the value then lives to the end of the <!-- doc-lint: ok -->
enclosing block, or to the function's end for a literal's work reference.  Guards
`loft-suite/rules/heap/H-Drop/2861-a-discarded-value-runs-its-hook-at-the-end-of-its-statement.loft`.
A fresh value whose type owns a droppable and which the program only READS — `len(mk())`,
`mk().h.n`, `for x in mk() { … }`, an `if` or `while` test — is bound to a hidden local in a
block around the expression, so its hook runs when that expression ends (`@FR-H-Drop`).  A value
handed on is not: a bind, a field store, an append, a copy that takes its source over, a return,
and a projection whose result is kept (`e = mk()[1]`).  Nor is the operand of a call whose
answer can hold it — a place return (`-> &T`), a closure that may capture it, an answer typed as
depending on a parameter — where that answer is kept; **`LOFT_NO_READ_KEEPER=1`** reads such an <!-- doc-lint: ok -->
operand as only read.  **`LOFT_NO_READ_SCOPE=1`** leaves the <!-- doc-lint: ok -->
value to the end of the function.  Guards
`loft-suite/rules/heap/H-Drop/2917-a-value-only-read-dies-at-the-end-of-its-expression.loft`.
A record update reads a `&` name as the record it links and writes through it
(`@FR-C-Ref`, `@FR-B-Ref-Write`, @C194): `u = Unit { hp: u.hp + 1, ..u }` with `u: &Unit` updates
the caller's record, and an update bound to a `&` parameter is built apart and copied into the
caller's record; **`LOFT_NO_UPDATE_THROUGH_LINK=1`** judges the base as declared (a `&Unit` base <!-- doc-lint: ok -->
is refused) and binds a `&` destination as the literal's own type, which re-points the parameter
at the base: the named fields land in the base and its store is freed twice.  Guards
`loft-suite/rules/binding/B-Copy/an-update-whose-base-is-a-link-*` and
`…/an-update-bound-to-a-link-parameter-copies-into-its-callers-record.loft`.
An update of a local from itself whose named fields read it (`u = Unit { hp: u.hp + 1, ..u }`), or of a place from itself (`v[i] = Unit { …, ..v[i] }`,
`@FR-B-Copy`, @PLN236 P4-N1) binds each value to a temporary, then writes the fields in place; the copy
rule covers each temporary as an author's bind (`Function::author_binds`), and a value that may write
the base, a function value's call included, keeps the copy (`Parser::stages_need_the_copy`).
**`LOFT_NO_UPDATE_STAGE=1`** builds every such update apart again: the same answers, a copy in and <!-- doc-lint: ok -->
a copy back.  Guards `loft-suite/rules/binding/B-Copy/a-self-update-whose-fields-read-it-*`, `…/an-update-into-a-place-*`.

**A growth's reach (`@FR-B-Disturb`, @C189, default-ON, both backends, scope pass):** a growth
ends the places one element read below its container and none deeper, in the walk (its
`reach`) and at a call handed the container and an element beside it (`arg_element_depth`).
**`LOFT_NO_GROWTH_REACH=1`** ends every place below a grown container again, which refuses
`e = &c.teams[1].parts[1]; c.teams += [t]; e.n = 20`.  It is the first bisect step for a link
or view into an inner collection that reads a wrong value after its holder's container grew.
Guards `loft-suite/rules/binding/B-Disturb/a-growth-leaves-a-place-inside-a-collection-an-element-holds.loft`
and `…/a-growth-ends-the-places-one-element-read-below-its-container.loft`.

**A link followed across an append in its frame (`@FR-B-Ref-Reshape`, @C191, default-ON, both
backends, parser rewrite):** a `&` element link bound by a pure projection is bound again by
that projection after an append the view walk can follow (`scopes::link_reaim`).
**`LOFT_NO_LINK_REAIM=1`** writes no re-bind and no fix-up, so `e = &v[1]; v += [x]; e.n = 20`
is refused again, and so are the same link across `v.insert(0, x)` and `v.remove(0)`, a link to
a vector or text field of an element or to a text element, and every move in a loop under the
bind.  It is the first bisect step for a link that names the wrong element after an append, an
insert or a removal, a kept copy that took a write meant for the vector or the other way round,
or a refusal across one that the rule says is followed.  Guards
`loft-suite/rules/binding/B-Ref-Reshape/a-link-follows-its-element-across-an-append-in-its-frame.loft`
and `…/a-link-follows-its-element-across-a-removal-or-an-insert-in-its-block.loft`.

**An element handed with its container follows it across the callee's growth
(`@FR-B-Ref-Reshape`, @C193, default-ON, both backends, parser rewrite):** a call that hands a
callee an element and the container the callee only appends to names the callee's by-index
form `f@ix<j>_<n>`, which takes the element's indices and binds the link on entry
(`scopes::by_index`); a link open across a call whose callee only appends is bound again after
it (`ViewWalk::disturb_via_calls`).  **`LOFT_NO_BY_INDEX=1`** makes no form, so `spawn(v[1], v)`
is refused again; it is the first bisect step for a write through an element that lands in the
wrong element, or is lost, after a call that grows its container.  **`LOFT_BY_INDEX=report`**
prints one line per hazard call, `by-index<TAB>caller<TAB>callee<TAB>taken` or the reason it
was declined, and `withdrawn` for a form whose body stays refused.  Guards
`loft-suite/rules/binding/B-Ref-Reshape/an-element-handed-with-its-container-follows-it-across-the-callees-growth-or-removal.loft`
and `…/an-element-handed-with-its-container-to-a-callee-it-cannot-follow-is-refused.loft`.

**A removal proved after the walk's current element (`@FR-I-Item`, @C190, default-ON, both
backends, scope pass):** a removal from the walked vector reached only where `x#index < k`
held, neither written since, leaves the loop variable a view (`scopes::index_proof`).
**`LOFT_NO_INDEX_PROOF=1`** copies the loop variable at every removal again, so the mark in
`while k > e#index { … v.remove(k) … } e.n += 100` is lost.  It is the first bisect step for a
loop variable that reads or writes the wrong element after a removal in its walk.  Guards
`loft-suite/rules/iteration/I-Item/a-removal-proved-after-the-current-element-leaves-the-loop-variable-a-view.loft`.

**A walk's index follows a move before its element (`@FR-I-Index`, default-ON, both backends,
parser):** each insert and removal in a registered walk's body that names the walked vector —
by the walk's own place resolution, so a literal, a parameter or a field source counts — gets
its fix-up beside it (`Parser::follow_moves_before_the_element`, `src/parser/walk_follow.rs`):
`x#index` one off where the move lies before `x`.  **`LOFT_NO_WALK_MOVE_FOLLOW=1`** writes no
fix-up, so `v.remove(0); v[e#index].n = 20` writes the element after `e`.  Guards
`loft-suite/rules/iteration/I-Index/a-walks-index-follows-a-move-before-its-element.loft`; the
removal proof keeping its facts across the fix-up (`index_proof::Prover::lowers`):
`…/I-Item/a-removal-proved-after-the-current-element-leaves-the-loop-variable-a-view.loft`.

**A walk's loop variable follows a move before its element (`@FR-I-Item`, default-ON, both
backends, parser and scope pass):** beside each followed move the loop variable is read again
at `x#index`, and a removal of its own element first copies it into the iteration's keep
local (`Parser::loop_views`, `src/parser/walk_follow.rs`); the scope pass then leaves the
variable a view across a move holding that re-read (`index_proof::followed_moves`).  Only
where every disturbance in the body is a followed move and a removal is the last move its pass
can make.  **`LOFT_NO_LOOP_VAR_FOLLOW=1`** keeps `(I-Item)`'s copy, so
`v.remove(0); e.n += 10` loses the write.  It is the first bisect step for a loop variable that
reads or writes the wrong element after an insert or a removal in its walk.  Guards
`loft-suite/rules/iteration/I-Item/a-loop-variable-follows-its-element-across-a-move-before-it.loft`.

**A match lowered once per arm (`@FR-M-Once`, default-ON, both backends, parse time):** a
guarded arm folds its guard into its own condition (`parser::control::guarded_arm`), so a
failed guard reaches the next arm by control flow and no arm is lowered twice;
**`LOFT_NO_GUARD_ARM=1`** builds the copying form, whose size grows exponentially with the
guards (`tests/match_once.rs` counts both).  It is the first bisect step for a wrong answer, a
leak or a crash in a `match` with guarded arms: a binding first written inside a folded
condition is the shape to suspect.  Guards `loft-suite/rules/matching/M-Once/`.  (An enum arm's
test as one op is the interpreter's alone, `LOFT_NO_TAG_JUMP`: `formal/rewrites.md` `(R-Fuse)`.)

**Store confinement across sibling blocks (default-ON, both backends):** a local reassigned
across sibling `if`/`else if`/`match` arms keeps only the store of the arm that ran:
`recover_backer` confines each block's store to its block, so the watermark grows with the
arms that run, not with the reassignment sites. **`LOFT_NO_CONF_RECOVER=1`** emits the pre-confinement form and is the first bisect
step for a wrong answer in a function that reassigns a local across sibling blocks. ⚠ The
soundness condition is `store_dead_after_block`, NOT the flag: a local READ after the blocks
does not confine, because freeing a confined store while the local still holds it returns the
wrong element on the branch NOT taken. QUALITY-history.md § Cluster III Route 2.

**Owner witness for a mixed-ownership local (issue #1336, default-ON, both backends):** a
heap-record local that OWNS after one assignment (a copy, a minting call) and VIEWS after
another carries a hidden `__own_<name>` naming the store it minted while it still holds it;
the IR releases it by store identity at the rebind or at scope exit, and the local itself is
never-free (`formal/ownership.md` @FR-O-Witness).  A bind of a store a compiler temp holds (an
element of a call's result, a `??` result) is a view to the witness, the lift temp of a call
whose field the local reads hands its store to the witness, and a call whose result the local
adopts never takes a pooled buffer, so every store the witness adopts has one owner.
**`LOFT_NO_OWNER_WITNESS=1`** emits the
pre-witness form: the first bisect step for a leak or a wrong answer in a local that is both
copy-bound and view-bound (a walker `cur: Node? = a; cur = cur.next`), and what the
`LOFT_NO_JOIN_OWN` positive controls set beside their own switch.

**A tuple member's write copy (default-ON, both backends):** a heap value written into a tuple
member (`t.0 = x`) that may answer a store something else owns is copied in, as a field's write is
(`@FR-T-Record`, `@FR-B-Copy`).  **`LOFT_NO_TUPLE_WRITE_COPY=1`** stores the value itself: the
first bisect step for a caller's value that changes through a tuple, or a store released twice
beside one.

**A value no name owns has a holder in a tuple (default-ON, both backends):** in `t = ((mk(5), 2),
1)` and `t.0 = (mk(7), 3)` the record, enum or keyed collection a call answers is bound to a work
ref of the frame first (`__ref_p2_N`), which frees it once and runs its hooks, as `k = mk(5); ((k,
2), 1)` does, and so is what an `if`, a `match`, a block or `!` hands a member at any depth (`(if c
{ K { … } } else { mk(5) }, 2)`); a tuple releases its own members only (`@FR-H-Free`,
`Parser::hold_unowned_members`). So is what a call only hands back (`(id(k), 2)`), which the bind
copies (`@FR-T-Cons`), and a choice of calls that may hand back what they were given: the member is
a copy of it, as `k = if …; (k, 2)` makes one. Any other value whose type names an owner and a
vector, which fills a buffer of the frame, take none. **`LOFT_NO_TUPLE_MEMBER_HOLD=1`** leaves the
call as it is: the first bisect step for a leak or a second release beside a tuple's member.

**The counted loop's second counter (@PLN157 § V-ab, default-ON, both backends):** a
`for i in a..b` whose start is not a literal runs a hidden `next` counter seeded AT `a`
(tested, yielded into `i#index`, then stepped) instead of a null-encoded counter that asked
`if !i#index { a } else { i#index + 1 }` on every iteration — a null test and a select LLVM
cannot fold, half the cost of a tight loop; a literal start already took P3b's single
counter seeded at `a - 1`, which a computed start cannot use because `a - 1` is the null
sentinel when `a` is the type's minimum.  **`LOFT_NO_NEXT_COUNTER=1`** emits the
null-encoded form again on both backends: the first bisect step for a wrong value out of a
counted loop whose start is a variable or an expression.  Every value the compare and the
step see is unchanged, so the edges are too — including issue #1525, an inclusive range to
the type MAXIMUM that never terminates on either form.

**`LOFT_NO_BYTE_COPY=1`** (`@FR-R-ByteCopy`, default-ON, scope pass, BOTH backends) makes
`for i in lo..hi { buf += [t.byte_at(i) as u8] }` push byte by byte again — with it off, the
loop is one append of the bytes `[lo, hi)` behind `0 <= lo && lo <= hi && hi <= size(t)`,
the loop as written running for a range the guard refuses — and is the first bisect step for
a wrong, missing or extra byte out of such a copy.  It turns off the rule's vector clause with it
(`for i in lo..hi { buf += [v[off + i] ?? d] }` as one slice append behind its in-range
guard) and `@FR-R-TextRun`, which builds on that clause: a byte vector filled only by such a
copy and read once by `text_from_bytes` is read in place by `text_from_byte_range`, so the
switch is also the first bisect step for a wrong text out of a decoder.
`LOFT_TRACE_BYTE_COPY=1` names each site admitted and each kept (`[byte-copy]`, `[text-run]`).

**`LOFT_NO_REPEAT_RUN=1`** (`@FR-R-RepeatRun`, default-ON, scope pass, BOTH backends) keeps a
literal that spells one constant four or more times (`[0.0, 0.0, 0.0, 0.0, …]`) as one push per
element — with it off, the run is a reservation, one template push and one doubling fill, as
`[0.0; n]` lowers — and is the first bisect step for a wrong element out of such a literal.
`LOFT_TRACE_REPEAT_RUN=1` names each run admitted.

**`LOFT_NO_STORE_SWAP=1`** (`@FR-H-SwapIn`, default-ON, runtime, BOTH backends) keeps the deep
copy of a rebind `x = f(…, x, …)` from a callee that minted its result — with it off, the two
stores' contents are exchanged and the released slot freed, where both records are their
store's root of the copied type and the type keeps its pointers inside its store — and is the
first bisect step for a wrong record after such a rebind.  Read at run time, so one binary
serves both arms.  `LOFT_TRACE_STORE_SWAP=1` names each exchange.

**`LOFT_NO_REBIND_OWN_BUFFER=1`** (`@FR-R-Rebind`'s own-buffer clause, default-ON, scope
pass, BOTH backends) keeps `(R-Rebind)` to plain locals: a builder's `d = step(d, …)`, where
`d` is the frame's own promoted return buffer, copies the step's result into `d` again — the
first bisect step for a wrong or stale record out of such a loop.  `LOFT_TRACE_REBIND=1` names
each site.

**`LOFT_NO_VEC_COPY=1`** (`@FR-R-VecCopy`, default-ON, scope pass, BOTH backends) makes
`for e in V { t += [e] }` push element by element again — with it off, the walk is
`t += V` where t is a local or the frame's hidden return or work buffer — and is the first
bisect step for a wrong, missing or extra element out of such a copy.  `LOFT_TRACE_VEC_COPY=1`
names each site admitted and each kept.

**`LOFT_NO_LITERAL_WALK=1`** (`@FR-R-LiteralWalk`, default-ON, parse time,
BOTH backends) makes `for x in [a, b, c]` build and walk the vector again — with it off, the
items are evaluated once into scalar temps and the loop is a counted select over them, no
vector on either backend — and is the first bisect step for a wrong value, order or count out of a loop over a literal of scalars.
`LOFT_REWRITE_CENSUS` counts its admissions as `R-LiteralWalk`.

**`LOFT_NO_FILL_LOOP=1`** (`@FR-R-PushFill`'s fill form, default-ON, IR phase, BOTH backends)
keeps `for _ in a..b { v += [c] }` a loop instead of one push and an `OpAppendCopy` — the
writers' reservation and window clauses then take it; `LOFT_NO_PUSH_FILL=1` turns the whole
rule off.  `LOFT_TRACE_IR_FILL=1` names each loop taken.

**`LOFT_NO_WRAPPER_INLINE=1`** (`@FR-R-Wrapper`, default-ON, scope pass, BOTH backends) keeps
a call to a stdlib one-op wrapper (`len(v)`, `sqrt(x)`, `v.clear()`) a CALL instead of its op —
the bisect step for a wrong length or libm value; it also keeps `(R-SplitTable)` from reading
`len` as its count.  `LOFT_TRACE_WRAPPER=1` names each call taken and each kept with why.

**`LOFT_NO_SLICE_TEXT=1`** (`@FR-R-SliceArg`'s range clause, default-ON, scope pass, BOTH
backends) keeps `text_from_bytes(v[lo..hi])` as a slice built in a store of its own and then
converted — with it off, the bytes are read where they lie, `text_from_byte_range(v, lo, hi)`
after the slice's bound statements — and is the first bisect step for a wrong text out of a
slice of bytes.  `LOFT_TRACE_SLICE_TEXT=1` names each site taken and each kept with why.

**`LOFT_NO_LITERAL_APPEND=1`** (`@FR-R-LiteralAppend`, default-ON, scope pass, BOTH backends)
keeps `t = T { … }; v += [t]` as a record minted for `t`, copied into the element and freed —
with it off, the literal is built in the element, as `v += [T { … }]` is — and is the first
bisect step for a wrong field in an element appended from a bound literal.
`LOFT_TRACE_LITERAL_APPEND=1` names each rewrite.  **`LOFT_NO_STOP_ENDED_LOCALS=1`** (`@FR-H-FreeTwice`, default-ON, BOTH backends) makes a generator stopped at a `yield` also release the locals whose block holds no `yield`, which have ended by then (`gen_facts::owned_store_locals`).  **`LOFT_NO_RET_ARM_COPY=1`** (`@FR-O-Complete`, default-ON, parse time, BOTH backends) copies a tail branch that can `return` from inside an arm WHOLE through a `_ret_src_N` local again, where each arm is otherwise copied into the return buffer where it ends: the first bisect step for a record freed twice, or left unfreed, at the exit of a function whose tail `match` has an early `return`.  **`LOFT_NO_NESTED_RETURN_DELIVERY=1`** (`@FR-F-Return`, default-ON, parse time, BOTH backends) delivers only a vector `return` that stands as a statement into the caller's buffer again, where a `return` inside an expression — a bind's value (`h = { if c { return []; } … }`, `h = x ?? return []`), a call's or a tuple's operand — is delivered the same way: the first bisect step for a vector store left unfreed by an early return from inside an expression.  **`LOFT_NO_LIFT_CALL_VIEW=1`** (`@FR-B-View`, default-ON, scope pass, BOTH backends) leaves a local bound from a declared view of a call's result (`json_parse(t).field("a")`, a `-> T[self]` native) typed an owner, beside the lifted temporary that holds the call's answer: the first bisect step for a store freed twice at such a bind.  **`LOFT_NO_ARGUMENT_CLOSURE_CONFINED=1`** (`@FR-L-CapOwn`, default-ON, scope pass, BOTH backends) lets a closure built as a call's argument inside a loop adopt what it captured, where it otherwise borrows (the callee only calls it, so its record ends with the statement): the first bisect step for a captured vector or record freed twice in a loop that passes a lambda.  **`LOFT_NO_RELAY_CAPTURE_BORROW=1`** (`@FR-L-CapOwn`, default-ON, scope pass, BOTH backends) lets a record that a nested lambda builds adopt a capture its enclosing lambda relays out of its own closure (asking the variable a write through the capture leaves behind, which the enclosing lambda never binds), where it otherwise borrows: the first bisect step for a captured store freed twice when a lambda that writes its capture builds an inner lambda over it. A scalar's `__cell_` capture asks the same (guard: `loft-suite/rules/closures/L-CapOwn/a-closure-nested-in-a-closure-borrows-the-scalar-cell-it-relays.loft`), and so does a closure the lambda writes into a fn field, whose record the field's other writers share (guard: `loft-suite/rules/closures/L-CapOwn/3049-a-field-closure-borrows-what-its-lambda-relays-whoever-else-writes-the-field.loft`).  **`LOFT_NO_LAMBDA_CLOSURE_PARENT=1`** (`@FR-L-CapWrite`, default-ON, parse time, BOTH backends) treats a lambda's body as no parent of the closures built in it again: its locals a nested closure writes are not boxed in cells on pass 2, and the end-of-body steps that settle its closures' storage (and refuse two closures writing one scalar) do not run — the first bisect step for a lambda whose nested closures answer differently from the same lines in a function (guard: `loft-suite/rules/closures/L-CapWrite/a-lambdas-own-scalar-a-closure-nested-in-it-writes-is-a-cell.loft`).  **`LOFT_NO_OWN_CAPTURE_COUNT=1`** (`@FR-L-CapWrite`, default-ON, parse time, BOTH backends) counts the closures over a written scalar by the record a fn field's closures share again, so two counters over a variable each, kept in one struct type, are refused as two closures over each: the first bisect step for a @C74 refusal that names a variable no two closures capture (guard: `loft-suite/rules/closures/L-CapWrite/two-counters-kept-in-one-struct-type-are-two-closures-over-a-variable-each.loft`).  **`LOFT_NO_EXCLUSIVE_CAPTURERS=1`** (`@FR-L-CapOne`, default-ON, parse time, BOTH backends) refuses two closures over a written scalar however they are built, where closures that cannot both be built on one run are otherwise admitted (guard: `loft-suite/rules/closures/L-CapWrite/closures-that-cannot-both-be-built-may-write-one-scalar.loft`).  **`LOFT_NO_KEPT_PARAM_FIELD=1`** (`@FR-L-Escape`, default-ON, parse time, BOTH backends) refuses a fn parameter written into a field that can hold a closure, where it otherwise keeps the function's number as a named function does (guard: `loft-suite/rules/closures/L-Escape/a-function-parameter-kept-in-a-field-compiles-whatever-the-callers-build.loft`).  **`LOFT_NO_ARM_VARIANT_PROOF=1`** (`@FR-N-Guard`, default-ON, parse time, BOTH backends) leaves a match arm's subject unproven, so a field only the arm's variants declare is read through the tag guard and warns: the first bisect step for a wrong field read inside a match arm (guard: `loft-suite/rules/types/N-Guard/a-match-arm-proves-its-subject-holds-the-variants-its-patterns-name.loft`).  **`LOFT_NO_PLACE_PROOF_END=1`** (`@FR-N-Guard`, default-ON, parse time, BOTH backends) ends a proof only at a write to the name it was made for, where a write by any other name of the place — a `&` link to it, the name a link names, a second `&` parameter of the same type — otherwise ends it too: the first bisect step for a narrowing warning that appeared after a write through a link, or one that is missing (guard: `loft-suite/rules/types/N-Guard/a-write-by-any-name-of-the-place-ends-the-proof.loft`).  **`LOFT_NO_PAR_INPUT_WRITE=1`** (`@FR-C-ParInput`, default-ON, parse time, BOTH backends) admits a `par` body that writes the source or a context argument its workers read again, which then answers as `(C-Par)` runs it — every worker before the body — and not as the sequential loop: the first bisect step for a `par` loop refused where it was accepted before (guard: `loft-suite/rules/concurrency/C-ParInput/a-par-body-writes-nothing-its-workers-read.loft`).  **`LOFT_NO_STACK_KIND_CELLS=1`** (`@FR-L-CapWrite`, default-ON, parse time, BOTH backends) leaves a tuple a closure writes as the closure's own copy, where it otherwise takes a cell as a scalar does: the first bisect step for a tuple capture that answers differently inside and outside its closure (guard: `loft-suite/rules/closures/L-CapWrite/a-tuple-a-closure-writes-is-a-link-to-the-outer-variable.loft`).  **`LOFT_NO_STOPPED_FRAME_CASCADE=1`** (`@FR-G-Hold`, `@FR-L-CapOwn`, default-ON, run time and the C writer, BOTH backends) releases a generator frame stopped before its end by the locals' ownership flags again, freeing each one's store plainly: the frame then releases what its body's own end releases — the locals that end frees, each after the drop routine the body runs on it (`gen_facts::stopped_cascade`, a closure record's cascade releasing what it adopted, a value's `operator drop`), and only where the local's scope holds every yield.  The first bisect step for a store left allocated, or a hook run twice or never, when a consumer stops a generator early (guards: `loft-suite/rules/closures/L-CapOwn/a-generator-stopped-before-its-end-releases-what-its-closures-adopted.loft`, `loft-suite/rules/coroutines/G-Hold/a-generator-stopped-before-its-end-releases-each-heap-local-its-end-releases-once.loft`).  **`LOFT_NO_ARGUMENT_BUILD_SHARE=1`** (`@FR-L-CapKeep`, default-ON, scope pass, BOTH backends) leaves a fn-ref set from a call whose argument builds a closure (`g = pass(fn(x) {…})`) out of the store-identity release that `g = pass(f)` takes, so the record the argument built and the fn-ref the callee hands back both release it: the first bisect step for a closure record freed twice where a callee returns the lambda it was given.  **`LOFT_NO_BRANCH_JOIN_SHARE=1`** (`@FR-L-CapKeep`, default-ON, scope pass, BOTH backends) leaves a fn-ref set from a value branch (`pick = if c { fwd } else { inner }`, a `match`, a nested branch) out of the store-identity release that `pick = fwd` takes, so the branch's binding and the arm it read both release the record: the first bisect step for a closure record freed twice where a branch chose an existing fn-ref (loft#2923).  **`LOFT_NO_CAPTURE_STORE_CLOSURE=1`** (`@FR-L-CapHeap`, default-ON, scope pass, BOTH backends) compares an arm of a join a closure record captured against the captured fn-ref ITSELF instead of its closure half (`OpFnRefClosure`), the store it holds: the C backend then refuses the program ("a reference expected, a Fn found") and the interpreter reads the fn-ref as a store (loft#2925).  **`LOFT_NO_RETURNED_CLOSURE_CONFINED=1`** (`@FR-L-CapOwn`, default-ON, scope pass, BOTH backends) reads a fn-ref, or a closure built in the argument, that a loop pass hands to a callee returning it to a holder of the pass (`g = pass(f)`) as a value read, so its record adopts what it captured from outside the loop where it otherwise borrows: the first bisect step for a captured store freed twice in a loop that passes a lambda through a callee that hands it back. <!-- doc-lint: ok -->

**`LOFT_NO_CLOSURE_OUTLIVES=1`** (`@FR-G-Call`, default-ON, scope pass, BOTH backends) leaves the
closure a generator call reads with the name it was called through, where it otherwise waits in a
local of the handle's block when that name is bound again, or moves into the frame when the
handle leaves (`src/scopes/called_closures.rs`): the first bisect step for a generator that
answers garbage, or a closure freed twice, after its fn local was rebound or ended.
**`LOFT_NO_STOP_FN_LOCALS=1`** (`@FR-G-Hold`, default-ON, run time and the C writer, BOTH
backends) leaves the closures a stopped generator's fn locals hold allocated
(`gen_facts::stopped_fn_locals`): the first bisect step for a closure freed twice when a consumer
stops a generator early.

**`LOFT_NO_PROMOTED_RETURN_IDENTITY_FREE=1`** (`@FR-O-Buffer`, default-ON, scope pass, BOTH
backends) withholds again, at an exit, the free of a local the returned argument names in its
deps — the local pass 1 renamed onto the caller's return buffer collects the deps of every bind
of it, so at an exit AHEAD of the bind that makes it view the local it names a store it does not
hold; with the switch off that local is released by store identity there
(`OpFreeRefIfDistinct(local, buffer)`, loft#2684).  The first bisect step for a double free at <!-- doc-lint: ok -->
an exit of a function that renames its buffer onto a local; guards
`loft-suite/rules/ownership/O-Buffer/2684-…` (`@catches:`).

**`LOFT_NO_LOOP_RECORD_RETURN_FREE=1`** (`@FR-R-LoopRecord`'s return paths, default-ON, the IR
phase, BOTH backends) leaves a `return` inside the nest of a kept loop record without its free,
where it otherwise frees the record first (loft#2681): a `return` written ahead of the record's <!-- doc-lint: ok -->
declaration — the head of a later pass, an outer loop of the nest — leaks the store an earlier
pass kept again.  It is the first bisect step for a double free at such a `return`, and the
cure switch of `loft-suite/rules/rewrites/R-LoopRecord/2681-…` (`@catches:`).  The family's
other switches are in [NATIVE_SWITCHES.md](NATIVE_SWITCHES.md) (`LOFT_NO_LOOP_RECORD`).

**`LOFT_NO_ARM_SCOPE_NEEDS_A_SCOPE=1`** (`@FR-H-Drop`, default-ON, the scope pass, BOTH backends)
declares a local in an `if` arm that opens no scope (an `else if`) as in one that does; a local
both inner arms bind is then pre-inited inside the `else` at the function's scope and released
at its end unwritten when an earlier arm ran.  **`LOFT_NO_COND_HOIST_ENTRY_INIT=1`**
(`@FR-H-Free`, the same pass) keeps a value block's hoisted temp's null-init in place on the
right of `&&` / `||`, where the other path skips it.  The records report both as
`store-unwritten-free`; guards `loft-suite/rules/heap/H-Drop/2759-…`, `H-Free/2761-…`.

**`LOFT_NO_SELF_UPDATE_REFILL=1`** (`@FR-H-Drop`, `(H-Spent)`, default-ON, the scope pass, BOTH backends) treats a
self-update (`r = Res { uses: r.uses + 1, ..r }`, built apart because it reads `r`) as moving `r` away for good: the hook
runs on the record still in use, and never at `r`'s scope end.  The cure is `scopes::handoff::value_moves_its_target`;
the records report `store-copied-lease`; guard `H-Drop/a-self-update-runs-its-hook-once-on-the-record-it-ends-with.loft`.
**`LOFT_NO_REFILL_PER_PATH=1`** (same rule and pass) lets a move stop a local's release on every path although the local
gets a new value in an arm, a block or a loop: the hook of that value never runs.  The cure is
`scopes::handoff::refilled_deeper`, the report is the same, and the guard is `H-Spent/3605-….loft`.

**`LOFT_NO_VIEW_RETURN_COPY=1`** (`@FR-F-Ret`, `@FR-B-Copy`, default-ON, generic instantiation,
BOTH backends) reads a whole record bind in a generic instance (`q = g`) as a view when the
instance returns a collection, and hands a returned projection up uncopied: `q.a` is answered as
a view of the record the instance frees, and `g.a` beside a minted path as an owned answer the
caller frees again.  The cure is `ViewWalk::binds_record` and
`Parser::owned_return_views`: a record bind copies, and an owned collection return copies every
leaf that projects a store into its one `__ret_copy`.  The records report it as use after end
and a second free; guard
`loft-suite/rules/calls/F-Ret/a-generic-returning-a-field-of-its-own-record-hands-up-a-copy.loft`.

**`LOFT_NO_PAR_EXIT_DROP=1`** (`@FR-C-Par`, `@FR-O-Complete`, default-ON, the scope pass, BOTH
backends) drops a `par` loop's results past its last row alone, so a `return`, a `?? return` or
a break of a loop around it leaves them standing: an outer `par` loop then reads the wrong rows,
and records and vectors leak.  The cure is `Scopes::par_rows`: the loop's `par_len` owns the
results, and every sweep that ends it drops them.  The records report a leak ("the results of a
`par` loop standing"); guard `loft-suite/rules/concurrency/C-Par/3054-…`.

**`LOFT_NO_ARM_BODY=1`** (`@FR-C-Arms`, `@FR-O-Complete`, default-ON, the scope pass, BOTH
backends) leaves the arms of a `parallel { }` block in the body around them, which the sweeps
that place releases and hooks do not walk: what an arm makes is never released, no
`operator drop` runs in it, and two arms that use one name share a slot.  The cure is
`arm_bodies::arms_apart`: before any pass of the scope pass an arm becomes a function of its own,
called with the enclosing locals it reads.  The records report a leak ("what an arm of a
`parallel` block makes has no release"); guards `loft-suite/rules/concurrency/C-Arms/3213-…`,
`3214-…`, `3215-…` and `C-Par/3211-…`.

**`LOFT_NO_PAR_PACK=1`** (`@FR-C-Adopt`, default-ON, at lowering, BOTH backends) hands over a store
per row of a `par` loop whose worker answers a record or a vector, so a loop of more rows than the
store table has numbers stops.  The cure is `variants::par_packed_type`: each worker packs its rows
into one store; guard `loft-suite/rules/concurrency/C-Adopt/3048-…`.

**`LOFT_NO_PAR_ROW_HOOK=1`** (`@FR-H-Drop`, `@FR-C-Det`, default-ON, the scope pass, BOTH backends)
runs no `operator drop` for the rows of a `par` loop.  The cure is `Scopes::hooked_par_rows`: a
round's end runs the hook of its row, as the end of an ordinary loop's body does for the local
`r = worker(x)`, and where the loop ends `Scopes::par_unreached` runs those of the rows no round
reached.  The store itself stays the queue's, so no store leaks with the switch on; the records
report the lost hook of each row the body only reads (`Run::par_rows_unhooked`).  Guard
`loft-suite/rules/heap/H-Drop/3053-…`.

**A value-struct parameter is the argument's value (@C198, `@FR-F-ParamValue`, BOTH backends):**
the parser gives each plain value-struct parameter (`self` and `V?` included) a shadow `__tp_<n>`
seeded with a copy; `opt::param_value_copy` drops the copy where no call can write a store and
the shadow is only read.  **`LOFT_NO_PARAM_VALUE_COPY=1`** (both runners and loft-in-loft) makes
no shadow: a callee's write lands in the caller's value.  **`LOFT_KEEP_PARAM_VALUE_COPY=1`** keeps
every copy; **`LOFT_TRACE_PARAM_VALUE_COPY=1`** prints each function's verdict and why.
Guards `loft-suite/rules/calls/F-ParamValue/`.  A value-struct capture no closure writes is copied
at the build only where a write can follow it (`@FR-L-CapScalar`, `rules/closures/L-CapScalar/`):
**`LOFT_NO_VALUE_CAPTURE_COPY=1`** shares every one, **`LOFT_NO_VALUE_CAPTURE_SHARE=1`** copies all.
A struct-enum capture is shared as a struct is (`@FR-L-CapHeap`,
`rules/closures/L-CapHeap/a-captured-struct-enum-is-shared-as-a-struct-is.loft`):
**`LOFT_NO_ENUM_CAPTURE_SHARE=1`** copies it into the record at the build instead.
