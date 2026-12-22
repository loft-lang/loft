<!--
Copyright (c) 2026 Jurjen Stellingwerff
SPDX-License-Identifier: LGPL-3.0-or-later
-->
# Port spec — @PLN236 P8: recursion depth

**Ported** by the stream that built it (owner, 2026-12-21), on `tuxedo-loft2` in `d957085aec` (rebased onto the porter's `tuxedo-porter` P7 port, `d595226e53`):
every section below has its loft twin, and the guard of § 2 was falsified on the port (with the
drop hook unread, lil refuses `n11` by name).  The spec stays as the map from each Rust change
to its twin.

Written for the porter, on `agents-work`.  The Rust change is on `tuxedo-loft2`, on top of the
2026-12-21 join (`origin/tuxedo-join-1221`): `git diff 406a8813fb <P8 tip> -- src/` is the
authority, and the commits name the tip.  It came out of `@PLN236` P8
([p8-recursion-depth.md](../236-feature-crossings/p8-recursion-depth.md)).  The rule:
`formal/rewrites.md` `(R-TailSelf)` as now written (the drop hook among the releases, the
copies the frame holds, the reasons a call is warned), and @C155 in
`DESIGN_DECISIONS_FAILURE.md`.

**Acceptance:** every cell of the P8 probe set, on the port:
`LOFT=<lil runner> doc/claude/plans/236-feature-crossings/probes/p3-field-links/run_probes.sh
doc/claude/plans/236-feature-crossings/probes/p8-recursion-depth` — 77 cells, every `EXPECT`
hand-computed; `d05`–`d07`, `c02`, `c05` and `n08` answer on `--ship` only, as documented.

## 1 — a release the tail finder reads (P8-D1)

- Rust `tail_frame::is_release` first asks `op_sets::is_release_statement` (a free, a drop hook
  `t_<n><Type>_#drop` or `_OpDropAll` cascade, a guarded one, a release with its reset); its
  own cases follow.  Loft twin: `selfhost/src/ir_tail_frame.loft` `is_release` asks
  `lib/loft_ir/src/own.loft` `is_release_statement`.  Without it the guarded hook call
  `if OpConvBoolFromRef(d) t_2DH_#drop(d) else null` after `__ret_N = …` hides the tail call.

## 2 — what the parser admits, the pass finds (the class)

- Rust `Data::tail_self_admitted: HashSet<u32>`: `definitions.rs` inserts the function when
  `tail_calls` on the source shape is non-empty and `admit_frame_at` admits, and removes it
  otherwise; `generics.rs` `warn_instance_tail` removes the instance first and inserts it when
  `admit_frame` admits.  `opt::tail_self::rewrite_program` asserts, where `tail_calls` on the
  lowered body is empty, that the function is not in the set: *"internal compiler error —
  `<name>` calls itself in tail position, but the lowered body hides the call from
  (R-TailSelf); LOFT_NO_TAIL_SELF=1 keeps the call — please report this program"*.

## 3 — a copy the frame holds (P8-D2, D3)

- Rust `tail_frame::held_copy(vars, p)`: the local or hidden argument `q` with
  `promoted_from(q) == p`, a label starting `__tp_`, and `p` a text or a record reference, `q`
  one of those or a `&text` (the text result's buffer); a tuple's copy is not held.
  `held_copies(vars, params, calls)`: the `(p, q)` pairs some tail call hands `q` at `p`'s index.
- `admit_frame_at`, per argument that is not the parameter itself: a `Var(q)` with
  `promoted_from(q) == p` is admitted when `held_copy(vars, p) == Some(q)`, else refused —
  *"parameter `{p}` (a `{type}`) is copied into this frame, and the jump cannot yet hand that
  copy on"*; any other argument for a held `p` is refused — *"parameter `{p}` (a `{type}`) is a
  copy this frame holds, which another tail call hands on as itself; a tail call can hand it on
  only as itself"*; a `Var(x)` whose `promoted_from(x)` is ANOTHER declared parameter `r` is
  refused — *"the call hands parameter `{p}` (a `{type}`) this frame's copy of parameter `{r}`,
  and the jump cannot yet move a copy into another parameter's place"*.  All three before the
  text and pointer checks.
- `opt::tail_self`: `Cx::held` from `held_copies` on the lowered body.  `rewrite_body` moves each
  held copy's entry seed before the loop, beside the return buffer's entry witness — `q = null`,
  a text's `q = p`, `OpDatabase(q, …)`, `OpCopyRecord(p, q, …)`, a `V?` parameter's
  `if OpConvBoolFromRef(p) { those } else null` — and asserts one was found.  `jump` leaves a
  held `p` whose argument is its `q` as it is.  `releases` drops every release (or guard around
  one) whose subject is a held `q`: only the return releases it.  Loft twins:
  `ir_tail_frame.loft`, `ir_tail_self.loft`.

- `tail_frame::delivery`: where the statement that writes the delivery place `x` is the
  second step of a two-step delivery (`two_step(ops, k, x)` on the operator before it: `tmp =
  E; x = tmp`), answers `(k, j, tmp)`, so `E` is in value position (P8-G1).
  `opt::tail_self::releases` drops every release whose subject is the delivery place: on the
  jump's path it was never written.

## 4 — the warning's text (P8-N1)

- `definitions.rs` and `generics.rs`: *"… this call stays an ordinary call, which a development
  build stops at 10 000 frames: {why}. …"*.  Loft twin: `selfhost/src/el_diag.loft` lines
  2578 and 2602.  `tests/error_messages/baseline/63_…expect` carries it.

## 5 — suite cells that land with the port

Three cells, landed in `loft-suite/rules/rewrites/R-TailSelf/` (loft-suite `tuxedo-loft2`
`2d363ef2`) once `lil_check.py` passed both halves on them: a local with a drop hook, a copy
the frame holds, a copy the jump cannot hand on.
