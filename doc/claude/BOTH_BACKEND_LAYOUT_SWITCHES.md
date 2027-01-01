<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend layout switches

Which switch turns off a LAYOUT choice that the interpreter and the compiled backends share —
where a field's value is stored — and what checks it.  The lowering rewrites are in
[BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md), which also lists the falsifiers every
entry here uses; the runtime policies are in
[BOTH_BACKEND_RUNTIME_SWITCHES.md](BOTH_BACKEND_RUNTIME_SWITCHES.md).  Because both backends
share the layout, agreement between them proves nothing: hand-computed cell values and the
switch A/B are the evidence.

## Layout: out-of-line fields

**A field whose type would contain its host is a child record (@C159, `@FR-L-OutOfLine`,
default-ON, both backends, at layout):** `left: Tree?` in `Tree` holds the number of a record
in `Tree`'s store, written by `OpSetChildRec` and read through `OpRefFromChildRec`.
**`LOFT_NO_OUT_OF_LINE=1`** lays nothing out of line, so such a type is refused again as one
that contains itself; it is the first bisect step only for a program whose types do not
recurse, since a recursive one stops compiling.  For a wrong value, a leak or a double release
in a recursive type, the falsifiers are `LOFT_STRICT_STORES=1` and `LOFT_POISON=1` against
hand-computed values (`loft-suite/rules/binding/B-OutOfLine/`).

**A type holding a linked one inline is laid out by reference too (@C145, `@FR-H-LongRef`,
default-ON, both backends, at layout):** when a stored `reference<P>` or a keyed collection
links `P`, a `vector<W>` with `W { p: P }` and a `vector<E>` whose variant holds a `P` become
`array`s, so a reference into such an element keeps its record while the vector moves
(`Stores::link_inline_holders`).  A tuple's `__tuple<…>` stays inline.
**`LOFT_NO_INLINE_HOLDER_LINK=1`** leaves the holders inline, and the reference reads the
element's old place after growth
(`loft-suite/rules/heap/H-LongRef/a-linked-type-held-inline-moves-out-with-its-holder.loft`).

**A `P?` slot of a referenced `P` keeps its payload in a record of its own (`@FR-H-Removed`,
`@FR-L-Null-Tag`, default-ON, both backends, at layout):** when a stored `reference<P>` targets
`P`, the `__nullable<P>` of every `P?` field, element and stored tuple member holds the tag and
the payload's 4-byte record id (`Data::payload_has_home`), so a null written into the slot,
through any channel, ends the record and a reference to it reads null.
**`LOFT_NO_PAYLOAD_HOME=1`** keeps the payload inline: the slot's null leaves its bytes, and the
reference reads a `P` the program never built
(`loft-suite/rules/heap/H-Removed/a-null-written-into-a-nullable-slot-ends-the-record-a-reference-names.loft`).

**A local a stored reference names is reassigned in place (`@FR-H-RefHome`, `@FR-H-Removed`,
default-ON, both backends, parser and scope pass):** `p = value` copies the value into `p`'s
record, so a reference reads the new value; `p = null` first sets to null each holder field the
compiler proves still names the record, with no test at run time, and refuses where it cannot
tell.  **`LOFT_NO_HOME_IN_PLACE=1`** reassigns such a local as any other: the reference reads
the freed store
(`loft-suite/rules/heap/H-RefHome/a-reassigned-home-local-writes-in-place-and-its-null-clears-the-references.loft`).
A tuple local's member is no such local: its whole write is refused where a stored reference may
name its record.  **`LOFT_NO_MEMBER_HOME_REFUSAL=1`** lets it through: the reference reads the
freed store
(`loft-suite/rules/heap/H-RefHome/a-whole-write-of-a-tuple-member-a-stored-reference-names-is-refused.loft`).

**A field write frees a call's answer once (both backends, scope pass):** `OpSetChildRec`, like
`OpCopyRecord` and `OpReplaceKeyed`, frees its source store under `COPY_FREE_SOURCE`, so the
call's `__lift_N` is read back as null after it and keeps no free (`OpSets::freed_source_arg`).
**`LOFT_NO_CHILD_REC_TAKES=1`** leaves `OpSetChildRec` out: the first bisect step for a
re-free (`LOFT_DOUBLE_FREE`) after `cur = f(…)` through a link (`B-Ref-Write/2433-…`).

**The writes into an out-of-line field that copy nothing (default-ON, BOTH backends).**  Each
switch restores the copy its rewrite removed, and is the first bisect step for a wrong value,
a leak or a double release in a user's tree or list at the shape it names; the falsifiers are
`LOFT_STRICT_STORES=1` and `LOFT_POISON=1` against hand-computed values.

| switch | rule | with it set | the shape |
|---|---|---|---|
| `LOFT_NO_MOVE_CHILD=1` | `@FR-R-MoveChild` (parse time) | the surviving subtree is copied into a fresh record and the old one released (`OpSetChildRec`) | an unlink: `h.f = h.f.g`, `cur = cur.left` through a field link, `slot = slot.right` through a slot parameter |
| `LOFT_NO_CHILD_LITERAL=1` | `@FR-R-InPlaceLiteral`, out-of-line clause (parse time) | the literal is built in a store of its own, copied in and the store freed | an insert: `t.left = Tree { … }`, `cur = Tree { … }` through a field link |
| `LOFT_NO_DIRECT_DEMOTE=1` | `@FR-R-Demote` (parse time) | the demote runs as its five-op form through a temporary record, not `OpDemoteRec`; over a field linking a tagged `__nullable<T>` record (`@C182`), its wrapper is placed, marked present, filled and adopted op by op | a front push: `h = T { …, f: h }`; a place push `h.f = T { …, f: h.f }` |
| `LOFT_NO_COPY_VIEW_WALK=1` | `@FR-R-CopyView`, walk clause (scope pass) | a cursor that only walks (`t = t.left`, a `match` payload stepped into it) is a copy again | a read-only lookup or a walk over a list |
| `LOFT_NO_LENT_ANSWER=1` | `@FR-R-LentAnswer` (after every body is settled) | a list answered out of an argument is copied into the caller's buffer, also where the caller only reads it | a walk over a list a function picks: `for c in children(n)` |
| `LOFT_NO_LENT_PARTS=1` | `@FR-R-LentAnswer`, list of parts | a list a function builds out of parts of its argument holds copies of them, also where the caller only reads it | a walk over the children of a node: `Bin { l, r } => [l, r]` |
| `LOFT_NO_HOST_STORE=1` | `@FR-R-HostStore` (after every body is settled) | a write-back `t.f = g(t.f, …)` mints a store per call and copies the result into `t`'s | the textbook recursion that builds a tree |
| `LOFT_NO_HOST_RESULT=1` | `@FR-R-HostStore`, literal clause | a call's answer handed to a literal's out-of-line field is copied in, not adopted by its number | `Add { l: gen(…), r: gen(…) }` |
| `LOFT_NO_HOST_NODE_STORE=1` | `@FR-R-HostStore`, result clause | a call inside an answered literal is handed the caller's buffer, not the literal's store: with no result bound before the literal each child's store leaks | `Add { l: dbl(l), r: dbl(r) }` in every arm of `dbl` |

`LOFT_TRACE_HOST_STORE=1` names each call `(R-HostStore)` admits or declines.  `LOFT_TRACE_LENT_ANSWER=1` does
so for `(R-LentAnswer)`, with the reason a call keeps its copy.
