<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->

# Both-backend closure switches

Which switch turns off a rewrite of a closure's captures, and what checks it: the scope a lambda
sees, a closure built in a loop, the owner slot through which a closure record holds a capture's
store, and its release.  The other lowering rewrites are in
[BOTH_BACKEND_SWITCHES.md](BOTH_BACKEND_SWITCHES.md), which also lists the falsifiers every entry
here uses.  Both backends share these rewrites, so agreement between them proves nothing:
hand-computed cell values and the switch A/B are the evidence (`loft-suite/rules/closures/`).

## Captures and their records

**`LOFT_NO_ENDED_CAPTURE_SCOPE=1`** (`@FR-B-Scope`, parse time, BOTH backends) offers a lambda
the locals whose block ended before it, so a closure written after a loop shares the loop body's
local — with it off (`Parser::enter_capture_scope`), such a name does not exist in the lambda:
an assignment there binds a local of the lambda's own and a read is refused.  The bisect step
for a closure after a block that reads or writes that block's local.
**`LOFT_LOOP_LOCAL_CAPTURE_UNCONFINES=1`** (`@FR-L-CapOwn`, the scope pass, BOTH backends) reads a
scalar capture, or a local the loop body binds, as a capture the loop REBINDS, so a closure
built as an argument in that loop is not confined to the pass — with it off
(`closure_keep::capture_set_in`), only a store-holding capture set both in the loop and outside
it unconfines the record, and a confined record borrows the function-scope stores it captures.
The bisect step for a closure built in a loop that frees an outer collection it captured.
**`LOFT_NO_REBOUND_CAPTURES=1`** (`@FR-L-CapKeep`, after the scope pass, BOTH backends) leaves
a loop-built closure over a local the loop re-assigns with the scope pass's releases alone — with
it off (`scopes/rebound_captures.rs`), a re-mint of a backing a record holds mints fresh, a rebuild
frees the capture no other name holds, the frame's end leaves a returned record its capture and
releases what a confined record's last pass detached after its cascade, by store identity
(**`LOFT_NO_RELEASE_AFTER_CASCADE=1`** puts them between cascade and free: it runs twice).
**`LOFT_NO_OWNER_HANDOVER=1`** (`@FR-L-CapOne`, after the scope pass, BOTH backends) leaves a
closure record that owns a capture through its owner slot (`<capture>__own`) releasing it at its
cascade — with it off (`scopes/owner_handover.rs`), a record released while another live record
captures the same store hands the ownership over.  The bisect step for a closure that reads a
store an earlier sibling closure released.
**`LOFT_NO_CAPTURED_PARAM_HANDOVER=1`** (`@FR-F-ParamRebind`, `@FR-L-CapHeap`, the scope pass,
BOTH backends) leaves a heap parameter that a closure captures and the body rebinds released by
its own guards alone — with it off (`Scopes::handed_param_stash`), a build hands the store the
parameter minted to the record's owner slot (`<capture>__own`) and points the parameter's entry
stash at it, a buffer the parameter was bound from is reset, and the record's next mint releases
what its slot holds.  The bisect step for a closure over a rebound parameter that reads a freed
store or a later rebind's value.
**`LOFT_NO_CAPTURED_RETURN_COPY=1`** (`@FR-O-Buffer`, `@FR-L-CapHeap`, the parser's return
promotion, BOTH backends) still renames a returned record local that a closure built in the
function captures onto the hidden return buffer.  With it off (`Parser::classify_ret_promotion`
answers `Bind`), the local keeps its own store and the return copies it into the buffer, so a
rebind after the capture, built apart, displaces no store the frame minted for the buffer.  The
bisect step for a leak of one store per rebind in a function that returns a captured local.
