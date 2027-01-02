<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend switches: `??` chains and nested literals

The switches over a `??` chain — how it groups, where its subject and its arms are held, how a
default is copied into the local it binds — and over a literal nested in another, on the
interpreter and `--native` alike.  The conventions every entry follows — the switch as the first
bisect step, the falsifiers that apply, why agreement between the backends proves nothing here —
are in [BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md), which holds the other lowering switches.

**A `??` chain is RIGHT-associated (loft#1612, `@FR-G-Assoc`, `@FR-B-Copy`, default-ON, both
backends, parse time):** `x ?? y ?? d` parses as `x ?? (y ?? d)`, so every operand is an ARM of a
plain `if` and an arm's bind is the copy `(B-Copy)` describes.  Left-associated, `(x ?? y) ?? d`
has a subject that is not a variable, which is hoisted into a `__ncc_N` temp that VIEWS the
operand it chose — so the destination shared that operand's store (a record on the interpreter, a
vector and a call-first chain on both).  Either grouping answers the same operand in the same
order, so no program's value moves with it.  **`LOFT_COALESCE_LEFT_ASSOC=1`** parses the old form
and is the first bisect step for a wrong value, a leak or a double release out of a chain of three
or more operands.  A chain the AUTHOR parenthesised with a default after it is
read without its brackets (`Parser::open_coalesce_group`), so it is the same chain; the same switch
keeps them.  One with a `return`, `break` or `continue` in it keeps its brackets, and any other
chain that hands the parser a hoisted subject is right-associated in the SCOPES pass
(**`LOFT_NO_COALESCE_REASSOC=1`** keeps the destination gate (`@FR-G-Assoc`), the bisect step for that).  A hoist that holds a whole LOCAL rather
than a projection — `(e as B?) ?? d`, `(if c { s } else { null }) ?? d` — is read by the arm lift
as that local, so the destination copies it as `(B-Copy)` says
(`loft-suite/rules/binding/B-Copy/1752-a-coalesce-over-a-whole-local-copies.loft`); a projection subject
keeps the view.  Beside them,
**`LOFT_NO_CHAIN_ARM_SINK=1`** stops a chain BLOCK being a sunk ARM of a branch — with it off,
`x: H = if c { s.h ?? b } else { mk(3) }` writes the chain out as a statement of its own, but ONLY
where every arm of that chain is owned, since an arm that views a place the program can still
reach owes the destination a copy the written-out `Set` cannot make — and is the bisect step for a
double release, a leak or an aliased record out of a branch with a `??` chain in one of its arms.
The destination of such a branch VIEWS each arm's chain temp (`@FR-H-FreeTwice`,
default-ON, scope pass, both backends): a `?? d` chain written out whole leaves the
destination's dependency on its `__ncc_N`, and a `?? return` chain's `_ncr_N`, released at an
outer scope, makes the destination's drop and free run only where it names another store.
**`LOFT_NO_CHAIN_ARM_VIEW=1`** reads the destination as an owner beside the temp again, and is
the bisect step for a record released twice out of `r = if c { f() ?? d } else { … }`
(`loft-suite/rules/heap/H-FreeTwice/2550-a-coalesce-arm-of-a-bound-branch-is-released-once.loft`).  When a closure captures that destination, its record takes the destination's release over from the build on, and the temp is let go with a null right after the build stores the destination, so every exit releases the temp plainly — the store before the build, nothing after it (`scopes::capture_builds::lift_viewed_capture`, `insert_lift_let_go`, `@FR-L-CapOwn`); **`LOFT_NO_LIFT_VIEW_CAPTURE=1`** frees it there again, the record's cascade and the temp each releasing it (`…/H-FreeTwice/2756-a-coalesce-return-arm-a-closure-captures-is-released-once.loft`).  The one-arm adoption is the same release: a captured local that adopted a literal's work-ref outside a join (`r = { …; G { … } }`, `r = id(G { … })`) has its record release that store, and the work-ref frees only where it holds another (`scopes::capture_builds::captured_adopter_released`, read by `pair_literal_buffers`); **`LOFT_NO_CAPTURED_ADOPTER_PAIR=1`** keeps the work-ref's plain free, the record's cascade and the work-ref each releasing it (`…/H-FreeTwice/2766-a-captured-adopter-of-a-literal-is-released-once.loft`).  A join's stores include those an arm answers through its tail: an arm that is itself a `??` (`b = if p { f() ?? g() } else { h() }`) ends in a branch whose default arm ends in its owner, and the capture's record may hold that owner's store, so the owner is released only where it holds another (`scopes::capture_builds::branch_arm_stores`, read by `join_capture_witness`); **`LOFT_NO_ARM_TAIL_STORES=1`** stops at the arm's block, the owner and the record each releasing the store (`…/H-FreeTwice/2877-a-coalesce-default-inside-a-branch-arm-a-closure-captures-is-released-once.loft`).
Three more decide who runs the HOOK of such a value (`@FR-H-Drop`, default-ON, both backends).
**`LOFT_NO_NCR_ARM_MOVE=1`** joins the bind on a `?? return` chain's `_ncr_N` again, so the
binding takes a deep copy and the copy and the temp each run the type's `OpDrop`.
**`LOFT_NO_LIFT_VIEW_MOVE=1`** keeps the store an arm's lift hands up, a copy or a part of a
call's answer, as the lift's own: the binding views it, and its frees decline where it names the
lift (`OpDistinctStore`), instead of the store moving into the owning binding
(`Scopes::lift_moves_into`).
**`LOFT_NO_WITNESS_NULL_PLAIN=1`**, **`LOFT_NO_WITNESS_SELF_PROJECTION=1`**,
**`LOFT_NO_WITNESS_PARAM_PROJECTION=1`** and **`LOFT_NO_WITNESS_LOCAL_PROJECTION=1`** keep the
identity test `OpDistinctStore(__own_x, x)` at a witnessed local's rebind to null, to a projection
of itself (`cur = cur.next`: by default a null test decides), of a declared parameter
(`s = c[5]`) and of a local no value of `x` flows into (`x = o.f`; both by default a plain
release) — `scopes/scan_set.rs`.
**`LOFT_NO_SPLICED_CHOICE=1`** reads a choice behind a spliced statement, or before the release of
an operand's temporary (`(f(mk()) ?? d).r`), as no choice (`use_analysis::is_value_choice`), so a record read out of `e?[0]` or `(e ?? [S { .. }])[0]` views
the list it came from after `e` is written, and its store is released twice
(`loft-suite/rules/heap/H-FreeTwice/a-part-of-a-defaulted-list-outlives-the-list.loft`).
**`LOFT_NO_VIEW_WITNESS_BUFFER_HOOK=1`** lets a literal's buffer skip its hook for a witness that
only views the chain's temp and releases nothing, so `r = f() ?? S { .. }` in a block or a loop
body runs the literal's hook nowhere.  **`LOFT_NO_RETURNED_HOOK_GUARD=1`** leaves a hook bare
where the return site made its free conditional on the store not being the one returned, so a
temp whose record the returned local took runs the hook the caller runs again.  **`LOFT_NO_BUFFER_HOOK_SCOPE=1`** lets a call's vector buffer run its hook at the function's
end over a binding whose own block has ended (`if c { w = mkv(); }`): that binding ran the hook
at its block's end and emptied the vector, so the second run releases nothing, and it names a
local outside its block; the same in front of the call that fills the buffer, where the binding
does not exist yet (`if c { return []; } return f() ?? [S { .. }];`).  Each is the
bisect step for a hook that ran twice or not at all out of a `??` chain beside a plain record
(`loft-suite/rules/heap/H-Drop/2552-a-chain-arm-beside-a-plain-record-runs-each-hook-once.loft`).
**`LOFT_NO_STORE_FLOW=1`** makes a record local's free at a record return conditional on its store
not being the one returned for every record local again, also one that no reference reaches from
the value returned (`StoreFlow`, `@FR-O-Derived`): the bisect step for a store the return
released that the caller still reads.
**`LOFT_NO_NCC_PROJECTION_VIEW=1`** takes a `??` subject that is a projection of a call's
answer (`pick(5).d ?? [9]`) for an owned vector again whenever its type names only the call's
buffer, so the temp frees the field after the call's lift released the record: the bisect step
for a store freed twice out of a vector field read through `??` in place (`@FR-H-FreeTwice`,
`loft-suite/rules/heap/H-FreeTwice/a-vector-field-of-a-calls-answer-read-through-coalesce-is-freed-once.loft`).
**`LOFT_NO_NCC_PLACE_SUBJECT=1`** takes a `??` subject that is a call declared `-> &T` or
`-> const &T` for an owned record again, so `p = f(s)?` moves the place into `p` and its release
frees the caller's store a second time: the bisect step for a double free out of a place answer
discharged with a default.  **`LOFT_NO_HOLDER_ARM_OWNERS=1`** writes a `??` subject's value branch
out per arm again when its holder is never freed, so a mint arm's store
(`(if c { f(s) } else { g(s) }) ?? d` taking `g`) has no owner: the bisect step for a leak out of
a branch subject that views on one arm and mints on another.  Both are falsifiers of
`loft-suite/rules/ownership/O-Complete/a-place-answer-discharged-with-a-default-owns-nothing.loft`
(`@FR-O-Complete`).

**A return copy reads a call's answer once and tests it (`@FR-N-Road`, default-ON, parse time,
both backends).**  A `-> S?` whose value is a call — a tail call, a block ending in one or in the
work ref a join gave it, a `??` of calls — copies the answer into its buffer only where the
answer is there.  **`LOFT_NO_RET_CALL_TEST=1`** copies it untested, so a callee's `null` becomes a
record of defaults (for an enum with fields, a record whose tag is 0): the bisect step for a
`-> S?` that answers a record for a miss (`loft-suite/rules/types/N-Road/a-record-copied-from-a-calls-answer-is-absent-where-the-answer-is.loft`).
A call through a function value is the same call: its slot's `fn(…) -> S?` says the answer may
be nothing, so the copy reads it once and tests it
(`loft-suite/rules/types/N-Road/2951-a-record-copied-from-a-value-calls-answer-is-absent-where-the-answer-is.loft`).

**A writable `-> &S?` of a record off every size cycle hands back its tagged slot (`@C182`,
`@FR-B-RefType-Return`, default-ON, parse time, both backends)**: the signature decides it
(`Parser::tagged_slot_form`, made between the passes and repeated where pass 2 parses the
definition), so `pin(h) = S { … }` fills an absent slot and `pin(h) = null` empties it, and a
call through a `fn(…) -> &S?` value decides the same from its type (`fnref_slot_return`).
**`LOFT_NO_SLOT_PLACE_RETURN=1`** reads the slot through its tag in the callee, as before: an
absent slot takes no write
(`loft-suite/rules/binding/B-RefType-Return/a-writable-place-return-fills-and-empties-its-slot.loft`).
**`LOFT_NO_SLOT_EXIT_CHECK=1`** admits every exit of a writable `-> &τ?`, the refusal of a place
that may be missing included (`Parser::missing_place_exit`;
`…/a-writable-place-return-of-a-place-that-may-be-missing-is-refused.loft`).

**A function value of an out-of-line place return calls a twin that takes the step to the
record (`@FR-B-RefType-Return`, `@FR-L-OutOfLine`, default-ON, parse time, both backends)**:
`g = rkid; g(t).key` reads the child, as `rkid(t).key` does (`Parser::fn_value_def`, the twin
`__pv_rkid`).  **`LOFT_NO_PLACE_VALUE_TWIN=1`** hands the value the callee itself, and its slot
is read as the record
(`loft-suite/rules/binding/B-RefType-Return/a-place-return-through-a-function-value-names-the-child.loft`).

**A whole write through a link to a tagged slot is written as the slot is (`@FR-B-Ref-Uniform`,
`@FR-B-Ref-Write`, default-ON, parse time, both backends)**: `r = &p.inner; r = I { … }` / `r =
null` set or clear the slot's tag, and the write leaves the link's type alone.
**`LOFT_NO_TAGGED_LINK_WRITE=1`** re-types the link to the value and copies the record where the
slot was meant, losing the write
(`loft-suite/rules/binding/B-Ref-Uniform/a-link-to-a-nullable-slot-fills-and-empties-it.loft`).

**A link to a struct-enum slot is read and emptied through its tag (`@FR-B-Ref-Uniform`,
`(L-Null)`, default-ON, parse time, both backends)**: `r = &h.e` with `e: E?`, a link to a
`vector<E?>` element and a `&E?` parameter hold the slot's record, so a read asks the tag word
and `r = null` clears it.  **`LOFT_NO_LINK_ENUM_SLOT=1`** reads the link as a handle (an absent
slot answers as a record of zeroes) and copies the null, which leaves the slot present.
**`LOFT_NO_MAYBE_SOURCE_OWNS=1`** names a call written into an `E?` slot through a source that
may be absent as a borrow, which leaks its record once per write
(`loft-suite/rules/binding/B-Ref-Uniform/a-link-to-a-struct-enum-slot-reads-and-empties-it.loft`).

**A writable place return of a struct-enum slot hands back the slot (`@FR-B-RefType-Return`,
@C182, `(L-Null)`, default-ON, parse time, both backends)**: `fn pl(h: H) -> &E? { h.e }` returns
the slot's record, decided from the signature, and the caller asks its tag word, so `pl(h) =
E { … }` fills an absent slot and `pl(h) = null` clears it.  **`LOFT_NO_ENUM_SLOT_RETURN=1`**
reads the slot through its tag in the callee, which refuses every such exit as a field that is
never null
(`loft-suite/rules/binding/B-RefType-Return/a-writable-place-return-of-a-struct-enum-slot-fills-and-empties-it.loft`).

**A format hole's subject held aside borrows what it views (`@FR-O-Borrow-Final`, default-ON,
parse time, both backends)**: `"{v[0]!}"` over a type with its own `operator to_text` holds its
subject in a temp typed with the subject's borrows, so the temp releases nothing of `v`.
**`LOFT_NO_HOLE_SUBJECT_BORROWS=1`** types it by the operator's parameter alone: the temp frees
`v`'s store at the end of the statement
(`loft-suite/rules/ownership/O-Borrow-Final/a-format-holes-subject-held-aside-borrows-what-it-views.loft`).

**A cast into a narrowed integer converts through `to_integer`, then narrows (`@FR-Op-Conv`,
`@FR-I-Narrow`, `@FR-W-Call`, default-ON, parse time, both backends)**: `k as integer` in a
`#width 32` file, or `k as i32?`, `k as u8 ?? 0` anywhere, calls the type's `operator
to_integer` and narrows its 64-bit answer as any integer is narrowed.  **`LOFT_NO_CONVERSION_NARROW=1`**
finds no conversion, and the cast is refused as an unknown cast
(`loft-suite/rules/operators/Op-Conv/a-cast-into-a-narrowed-integer-converts-through-to-integer-then-narrows.loft`).

**A checked cast into `i32` asks the storage width (`@FR-I-Narrow-Opt`, default-ON, parse time,
both backends)**: `x as i32?` and `x as i32 ?? v` of a 64-bit integer answer null, or `v`, past
the i32 range, as the checked cast into any narrow integer does.  **`LOFT_NO_CHECKED_I32_CAST=1`**
asks the range alone, which `integer` shares with `i32`, so both forms answer the 64-bit value
(`loft-suite/rules/types/I-Narrow-Opt/a-checked-cast-into-i32-answers-null-past-its-range.loft`).

**A nullable field of a type on a size cycle is out of line wherever it sits (`@FR-L-OutOfLine`,
@PLN236 C18 step 5, default-ON, layout, both backends)**: `h.u: Tree?` in a `Holder` that lies
on no cycle is a child record, so a link, a `-> &Tree?` place return and a link of one fill and
empty it.  **`LOFT_NO_HOLDER_OUT_OF_LINE=1`** keeps it a tagged in-line record, through which a
fill or a `null` is lost
(`loft-suite/rules/layout/L-OutOfLine/a-holders-field-of-a-recursive-type-is-a-child-wherever-it-sits.loft`).

**A generic enum's variant binds a type variable through its enum (`@FR-G-Type`, `@FR-C-Var`,
default-ON, parse time, both backends)**: `o = Yes { v: 5 }; has(o)` binds `has<T>(o: Opt<T>)`'s
`T` to `integer`, and `has(No)` is refused naming `T`.  **`LOFT_NO_VARIANT_TYPE_BIND=1`** matches
the variant as itself again and hands an unbound call the template, which refuses `has(o)` and
reports `has(No)` as an unknown definition
(`loft-suite/rules/interfaces/G-Type/a-generic-enums-variant-literal-names-its-type-argument.loft`).

**A `-> &(…)` is the `__tuple<…>` record whatever its members (`@FR-B-RefType-Return`,
`@FR-T-Ref-Rep`, default-ON, parse time, both backends)**, and in such a function a struct's tuple
field is read with its address.  **`LOFT_NO_TUPLE_PLACE_RETURN=1`** declares an all-scalar one a
stack tuple again, which refuses `fn pair(h: Holder) -> &(integer, integer) { h.p }`
(`loft-suite/rules/binding/B-RefType-Return/a-tuple-place-return-names-the-record-whatever-its-members.loft`).

**A variant on the left of an operator reads as its enum (`@FR-Op-Left`, `@FR-C-Var`,
default-ON, parse time, both backends)** where the variant declares no operator of its own:
`a = Num { v: 2 }; a + b` takes `Expr`'s `plus`.  **`LOFT_NO_VARIANT_OPERATOR=1`** asks the
variant alone again, which refuses the program — the bisect step for an operator call that
resolves to an enum's member where a variant's was meant
(`loft-suite/rules/operators/Op-Left/a-variant-on-the-left-takes-its-enums-operator.loft`).

**A `-> vector<T>?` whose tail is `null` delivers into its buffer (`@FR-N-Road`, `@FR-O-Buffer`,
default-ON, parse time, both backends)**, as every other vector return does: its early
`return [lit]` fills the caller's buffer and its signature names the buffer, so a caller declared
above it and one below lower the call alike.  A tail `return null;` is such a tail.  A null exit
answers the buffer marked absent only where the signature names it (`LOFT_NO_NULL_EXIT_BUFFER`
off answers the null handle everywhere); a buffer the signature does not name, answered, was
freed twice
(`loft-suite/rules/types/N-Road/a-nullable-vectors-null-exit-reads-null-at-every-call-site.loft`).
**`LOFT_NO_NULL_TAIL_DELIVERY=1`** returns the frame's own store again, and **`LOFT_NO_NCR_COLLAPSE=1`** leaves `x = f() ?? return null; x` on
the call's own work ref instead of handing it the buffer: the bisect steps for a store left per
call by a function that hands a nullable vector on
(`loft-suite/rules/ownership/O-Buffer/a-nullable-vector-answered-by-an-early-return-is-delivered-into-the-buffer.loft`).

**An early exit answering a call's own store is copied into the buffer (`@FR-O-Buffer`,
default-ON, parse time, both backends).**  A function whose signature names its return buffer
answers it on every exit; a call that answers a store of its own — a bodiless native whose
declared vector names no argument (`parse`, `list_dir`), a call through a function value — never
writes it, so `return <call>` binds the answer to a local the scope frees and copies it in, as
`r = <call>; return r;` does.  The same holds for the tail, for an arm of an `if` or a `match`
and behind `!`, and for a call that takes no buffer, such as an instance of a generic
(`3540-an-exit-that-hands-on-a-list-fills-the-buffer.loft`).  **`LOFT_NO_MID_FORWARD_DELIVERY=1`** returns the call's store
again: the caller reads the buffer and the call's store is left to the run-time hand-up or leaks
— the bisect step for a store left per call by an early `return` of a native's answer
(`loft-suite/rules/ownership/O-Buffer/an-early-exit-answering-a-calls-own-store-is-copied-into-the-buffer.loft`).

**A generic function that hands on a call's list fills the caller's buffer (`@FR-O-Buffer`,
default-ON, parse time, both backends).**  Where an exit of a template answers a call that
builds its list in a buffer, every exit of that template delivers into the template's own
return buffer, as an instance's twin without a type variable does.
**`LOFT_NO_TEMPLATE_DELIVERY=1`** hands the call up as it stands again: the template releases the
buffer the answer is in, and the caller releases it a second time
(`loft-suite/rules/ownership/O-Buffer/a-generic-function-that-hands-on-a-calls-list-fills-the-callers-buffer.loft`).

**An enum's method that answers a list answers its caller's buffer (`@FR-O-Buffer`, `@FR-F-Recv`,
default-ON, parse time, both backends).**  The function the compiler writes to choose a variant's
own method hands its return buffer on to that method, so its result borrows the buffer.
**`LOFT_NO_DISPATCH_DELIVERY=1`** types the answer as a store of its own again: a caller that uses
the list in place releases it and the buffer, which are one store
(`loft-suite/rules/heap/H-FreeTwice/3431-a-list-answered-by-a-variants-method-is-freed-once.loft`).

**An absent list handed back is null in the buffer (`@FR-L-Null`, `@FR-O-Buffer`, default-ON,
parse time, both backends).**  A tail that views a list of a parameter (`{ e }`, `{ v[i] }` for a
result `vector<T>?`) is copied with its absence by `OpReplaceVector`.  **`LOFT_NO_ABSENT_VIEW_COPY=1`**
answers the absent element itself, which still names the list it lies in: a caller through a
function value releases that list.  Guard
`loft-suite/rules/layout/L-Null/an-absent-element-handed-back-names-no-store.loft`.

**A nested literal is written into its field (@PLN164 C6, `@FR-R-InPlaceLiteral`, default-ON,
both backends, parse time):** `sc.ops += [Op { paint: Paint { … } }]` writes `Paint`'s fields
into the element's `paint` field instead of building a store of its own and copying it —
only where the outer record is fresh (an appended element, a construction temporary), so
nothing can read the place while it is written (parse row −6–7 %).
**`LOFT_NO_NESTED_IN_PLACE=1`** builds and copies again, and is the first bisect step for a
wrong field, a leak or a double free in a record built from a nested literal.
**`LOFT_NO_APPEND_STAGING=1`** (loft#1548, `(E-Asgn-Compound)`) lets an appended literal's
field expressions run between the element's mint and its finish again — with it off, a field
that reads or grows its own container (`s.qs += [Q { b: g(s) }]`) is evaluated first; it is
the bisect step for a lost or overwritten element out of such an append.
**`LOFT_NO_LOOP_BUILD_SNAPSHOT=1`** (`@FR-O-Detach`) lets a vector a loop builds apart from the
local it is assigned to (`v = [f(v)]`, `v = if c { w[0..len(v)] } else { w }`) empty its buffer
before the build reads that local — with it off, the reads are taken first; it is the bisect
step for a zero, an empty vector or a null element from the second pass on.
**`LOFT_NO_GUARDED_HOLDER_PLACE=1`** (`@FR-E-Asgn-Compound`) lets a list in a variant's record or
a tuple member's record (`s.w = [9] + s.w`, `t.0.w = [len(t.0.w)]`) be cleared before the value
that reads it — with it off, the list is copied first, as a plain record's is; it is the bisect
step for a list that lost what it held in such a write.
**`LOFT_NO_REPEAT_COUNT_STAGING=1`** (`@FR-E-Asgn-Compound`) takes the count of a repeat that is
evaluated ahead of the list it goes into (`v += [7; len(v)]`) for a `return`, so the function ends
there; it is the bisect step for code after such a write that never runs.

**A literal assigned to the record it reads reads the old record (`@FR-E-Record`, `@FR-B-Copy`,
default-ON, parse time, both backends):** a field that reads a PART of the target (`a = T {
left: a.right, right: a.left }`, `o = O { a: o.b, b: o.a }`) is copied into a temp of its own
before the build re-initialises the place; a read of the target place whole moves into the new
record (`@FR-R-Demote`'s place clause).  **`LOFT_NO_PART_READ_COPY=1`** stages the read as a view
of the place again, which the re-init frees or zeroes, and is the first bisect step for a lost
child or a zero field out of such a rebuild
(`loft-suite/rules/operational/E-Record/a-literal-assigned-to-the-record-it-reads-reads-the-old-record.loft`).

**`LOFT_NO_LIFT_CALL_VIEW=1`** (`@FR-B-RefType-Return`, `@FR-H-FreeTwice`, default-ON, scope pass,
BOTH backends) omits `returned_ref` user accessors (`make_holder().view_pool()`) from
`call_view_root`, leaving a single-bind local or `_par_ex` slot without its dep on `__lift_N` so
both release the store; it is the bisect step for a view bound directly to a lifted temporary's
place-returning call.  **`LOFT_NO_LITERAL_MEMBER_VIEW=1`** (`@FR-H-Drop`, `@FR-H-Copy-Refuse`, parse time, BOTH backends) copies a droppable member of a struct-literal temp out again where it is handed to a call or read through (`take(O { h: H { … } }.h)`, `O { … }.h.id`) — with it off, that member is read where it lives, through the work-ref the literal delivers into (`Parser::call_member_view`), and a copy of it placed in a new structure is refused as a member of the container (`lease::literal_member_root`) — and is the bisect step for a hook run twice out of such a temp.  **`LOFT_NO_BUFFER_MEMBER_VIEW=1`** (`@FR-H-Drop`, `@FR-H-Elide`, parse time, BOTH backends) copies a droppable member of a call result the callee delivers through its hidden return buffer (`mk().h.n` with `fn mk() -> S { a = S { … }; a }`) out again, and the result is released whole beside the copy — with it off, that member is read where it lives, through a work-ref that adopts the minted store (`Parser::call_member_view`) — and is the bisect step for a hook run twice out of such a result.  **`LOFT_NO_UNWRAP_MEMBER_VIEW=1`** (`@FR-H-Drop`, `@FR-H-Elide`, parse time, BOTH backends) does the same for a member of a `!`-unwrapped call result (`mk(1)!.h.n` with `fn mk(a: integer) -> S?`): with it off, the unwrap's temp becomes the work-ref the member is read through, after the absence test (`Parser::call_member_view`); guarded by `loft-suite/rules/heap/H-Drop/a-member-of-an-unwrapped-call-result-read-through-is-released-once.loft`.  **`LOFT_NO_LITERAL_MEMBER_COPY=1`** (`@FR-H-Drop`, binding.md B-Copy, parse time, BOTH backends) binds a member that owns no droppable out of a struct-literal temp as an alias again (`r = Q { g: G { … } }.g`): the binding takes the literal's record for its own and it and the literal's work-ref each free the store; with the cure the bind copies the member (`Parser::projects_a_literal_temp`) and a member handed on is read through the work-ref (`…/H-Drop/2765-a-member-of-a-struct-literal-temp-bound-is-released-once.loft`).

**`LOFT_NO_TUPLE_PAR_EX=1`** (`@FR-O-Borrow`, `@FR-C-Det`, default-ON, parse time, BOTH backends)
skips rooting inline store-carrying tuple context arguments (`par(r = w(x, (cfg, "p")), n)`) into a
frame `_par_ex` slot, leaving minted tuple member copies as unrooted call temporaries.

A loop's arm lifts (`x = alt(x) ?? y`) are made before its body is scanned, so an exit ahead of
the bind frees them (`@FR-O-Complete`; `Scopes::pre_make_loop_arm_lifts`); **`LOFT_NO_LOOP_PRE_LIFT=1`**
makes each at its bind, and a `return` before it leaks the store the last pass left there.
Guards `loft-suite/rules/ownership/O-Complete/an-arm-lift-in-a-loop-is-released-at-an-early-return-ahead-of-its-bind.loft`.
The text a value block in a loop hands out (`v[0]!`, `f(r) ?? continue`) is homed the same way where the
body returns (`@FR-H-Free`; `Scopes::pre_home_loop_text_tails`); **`LOFT_NO_LOOP_TEXT_HOME=1`** homes it at
its block, and a `return` before it leaks the last pass's text on the interpreter.  Guard
`loft-suite/rules/heap/H-Free/3104-a-return-in-a-loop-releases-the-text-a-later-block-read.loft`.
A `match` that hands a view of its subject to a call, a literal or a receiver keeps the subject to the
end of the scope around it (`@FR-O-Borrow`; `Scopes::home_match_subjects`);
**`LOFT_NO_MATCH_SUBJECT_HOME=1`** releases it as the match ends, ahead of the read.  Guard
`loft-suite/rules/ownership/O-Borrow/3107-a-match-handed-to-a-call-keeps-its-subject-for-the-reader.loft`.
A bind the scan writes out per arm is scanned again, and which locals own their store only after an
early exit is asked of that form alone (`@FR-H-FreeTwice`; `scopes::check`);
**`LOFT_NO_LATE_OWNER_REFRESH=1`** carries the answer of the value form, which copies where the arms
view, and a view of a list's element is freed beside the list.
An arm that names the local it rebinds keeps the record (`x = alt(x) ?? x`), also when an earlier
block bound and ended a local of that name: the arm is read through the split `(B-Scope)` made of
the name (`@FR-H-Drop`, `arm_bind`).  **`LOFT_NO_SELF_REBIND_MAPPED=1`** compares the parser's
number, so the arm reads as another local: the record is copied and the one the local held is
dropped while it still holds the copy.  Guards
`loft-suite/rules/heap/H-Drop/a-coalesce-that-keeps-the-local-it-rebinds-drops-nothing.loft`.
A local a `return` answers before a `??` binds it (`if k { return x; } x = alt(x) ?? y`) is never
the return buffer: its binds mix ownership, so it is witnessed and every copy into it lands in a
fresh store, while the buffer is written in place (`@FR-O-Witness`, `@FR-O-Buffer`).  Pass 1
renames it onto the buffer at the `return`, before it has read the bind, so it takes the rename
back once the body is whole and pass 2 copies the local into the buffer at each return
(`Parser::unrename_mixed_mid_return_locals`).  **`LOFT_NO_MIXED_MID_RETURN_UNRENAME=1`** keeps the
rename: the store a bind displaces leaks, and a run that took the subject temp's store frees it
twice or reads it after its release.  Guards
`loft-suite/rules/ownership/O-Witness/a-local-a-return-answers-before-a-coalesce-binds-it-is-copied-into-the-buffer.loft`.
The same holds for a returned nullable record local bound by a call that may answer an argument
living in a temporary (`t = pick(t, mk(k).code)`), at the tail as well: the temporary has no
variable the dep list could name (`Parser::nullable_record_views_a_temp`).
**`LOFT_NO_TEMP_VIEW_UNRENAME=1`** keeps the rename, and the temporary's store is freed twice.
Guard `O-Buffer/3057-…` in
`loft-suite/rules/`.

A `??`, `if` or `match` written to a nullable slot is bound to a name first when one of its arms
is a captured record or a variable that holds one, so the slot takes a copy and the variable keeps
its record (`@FR-H-FreeTwice`; `Parser::name_coalesced`).  **`LOFT_NO_COALESCE_NAME=1`** writes the
join directly, and the slot's copy releases the captured record.  Guard
`loft-suite/rules/heap/H-FreeTwice/2949-a-join-over-a-captured-record-is-written-to-a-slot.loft`.
Where one arm of a choice lends (a local, a parameter, a part) and another keeps what it made in a holder of the
compiler (a `??`, a check `f()!`, a literal), the two differ in who owns the value, and the name or the field
that takes the choice released the record beside the holder, or nobody did (`@FR-H-FreeTwice`, `@FR-H-Move`).
Five rules settle it, each with its switch.  Such an arm is given a name of its own, which takes the holder's
record over (`Parser::name_discharged_arms`): **`LOFT_NO_ARM_JOIN_NAME=1`** leaves it in the holder.  A local that
one arm makes a view counts as viewed when its owner witness is chosen (`scopes::witness::bind_kinds`):
**`LOFT_NO_VIEW_CHOICE_WITNESS=1`** gives it no witness, and the record it takes next is left behind.  A check's
holder keeps its record where the name releases nothing (`scan_set`): **`LOFT_NCR_MOVES_INTO_VIEW=1`** hands it
over, and it is left behind.  A literal for a `T?` slot whose payload is taken out again is built as the plain
record whatever its type (`Parser::plain_literal`): **`LOFT_PLAIN_LITERAL_HOOKS_ONLY=1`** does so only for a type
with a hook, and the wrapper releases the payload as well.  The witness of a local takes over the literal with a
hook that an arm built (`scopes::takes_witnessed_literal`): **`LOFT_NO_WITNESS_LITERAL_MOVE=1`** leaves it in its
buffer, and the hook runs one pass late.  Guards, in `loft-suite/rules/heap/`: `H-FreeTwice/3349-a-local-given-…`
for the first four, `H-Drop/3347-a-literal-beside-a-part-…` for the last.

A temp an arm hands out is moved past the arm's releases also when its release stands behind a
test per hidden buffer of the callee (`@FR-H-FreeTwice`; `scope_free_op_var`).
**`LOFT_NO_GUARDED_RELEASE_VAR=1`** sees only a bare release, and
`return if c { a } else { f(a, k) ?? a }` frees the record it answers.  Guard
`loft-suite/rules/heap/H-FreeTwice/a-coalesced-answer-leaves-an-arm-whose-callee-takes-two-buffers.loft`.

A discharge or a diverging coalesce is the bound value wherever it stands: at the tail of a value
block (`x = { f()! }`), in an arm of an `if` or a `match`, as a comprehension's body
(`@FR-H-FreeTwice`, `@FR-O-Buffer`; `scopes::buffers::coalesce_tail_calls`), so the local and the
buffer the call was handed release one store once.  **`LOFT_NO_NESTED_COALESCE_WITNESS=1`** reads
the value alone, and both release it.  Guard
`H-FreeTwice/a-call-that-ends-a-value-block-is-released-once.loft` in
`loft-suite/rules/`.

A call that answers a keyed collection of its own is handed no buffer, so `f()!` and
`f() ?? return` hold its store in a work-ref the frame releases, and the value is copied out of it
or viewed (`@FR-H-FreeAll`, `@FR-H-FreeTwice`; `null_coalesce_exit`, `container_dep`).
**`LOFT_NO_KEYED_DISCHARGE_OWNER=1`** holds it in a plain temp: the store leaks, and a `match`
around two such arms reads it after its release.  Guard
`H-FreeAll/a-discharged-call-that-answers-a-keyed-collection-is-released-once.loft` beside the
last.

**A checked keyed default hands its collection on (`@FR-H-FreeTwice`, `@FR-H-Move`,
default-ON, both backends).**  As an arm of a `??`, `f(2)!` is `f(2)`'s answer with its absence
asked about, so the value of the `??` owns the collection and the `!` keeps nothing of it
(`Parser::hand_over_discharged`; the scope pass reads such a block as the call it checks,
`use_analysis::discharged_value`).  **`LOFT_NO_KEYED_DISCHARGE_MOVE=1`** leaves the `!` its owner,
and the value releases the collection a second time.  A default that may answer its own argument
(`f(a) ?? same(d)`, called by name or through a function value) makes that argument a base of the
value's guarded free; **`LOFT_NO_NCC_ARGUMENT_ARM=1`** reads it as a fresh answer, and `d` is
released under its reader.  Guard
`H-FreeTwice/3252-a-checked-default-gives-its-collection-to-the-value.loft`.
Where that argument is another call's answer (`f(a) ?? same(g(2))`, `same(g(2))!`), its temp lives
as long as the statement that reads the value (`Scopes::keyed_arguments_answered`);
**`LOFT_NO_KEYED_ARGUMENT_HOIST=1`** releases it at the end of the `!`, before the read.  A keyed
name bound to `f(a) ?? r(2)`, `r` a function value, owns its copy;
**`LOFT_NO_KEYED_JOIN_OWNS=1`** makes it borrow the arm's temp, and the copy leaks.  Guard
`H-FreeTwice/a-default-that-answers-its-own-argument-releases-it-once.loft`.

A local that takes the store of a `??` (`Function::is_join_moved`) owns what every arm beside it
hands over as well: the record a literal stands in and the copy of an answer that may be an
argument's are reset behind the bind (`scopes::scan_set::moved_join_holders`), and the local
borrows from none of the temps it took (`Scopes::lift_join_arm_tails`), so it releases what it holds.
**`LOFT_NO_MOVED_ARM_STORE=1`** leaves the literal to its buffer, which releases it a second time
once the local is bound again to a part of another value, and lets the local borrow from the temps
that are reset, so that nothing releases the record.  Guard
`H-FreeTwice/3291b-a-bind-to-an-if-takes-the-literal-and-the-call-beside-its-join.loft`.

**A returned choice hands its store up in the arm that chose it (`@FR-H-FreeTwice`, `@FR-H-Move`,
default-ON, both backends).**  `return (if c { ident(V { … }) } else { V { … } }) ?? p` binds the
`??` temp to the store of the arm that ran, and the releases of the exit follow it.  The arm
that hands a temp's store up reads it out through an alias and leaves the temp the null sentinel,
so the release of the temp stays plain (`scopes::arm_takes::take_in_arms`);
**`LOFT_NO_ARM_TAKES=1`** leaves the store in the temp, and it is released twice.  An arm that
chose a parameter copied it into a lift, and the return hands that copy up
(`chosen_is_left_to_the_return`); **`LOFT_NO_CHOSEN_HAND_UP=1`** copies the copy, and the lift's
record leaks.  A copy of the return buffer that one arm declares is not named at the exit;
**`LOFT_NO_ARM_COPY_RELEASE=1`** releases it there, from a slot no path wrote.  A buffer whose
adopter declines on it keeps its own release;
**`LOFT_NO_DECLINED_BUFFER_FREE=1`** resets the buffer, and the record leaks.  Guard
`H-FreeTwice/3588-a-returned-choice-with-a-default-releases-each-record-once.loft`.
