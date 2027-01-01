// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//
// @PLN102 arc-E flip-gate — the E1 diagnostic CODE-SET gate (flip-gate-coverage-gaps.md
// Finding 1). E1 declares the diagnostic CODE (a kebab-slug, rendered
// `error[shift-amount-out-of-range]:`) the FROZEN machine handle — prose stays
// improvable, the code is the contract. The `code!` harness STRIPS the tag
// (`testing.rs::strip_diag_code`) and no golden pinned the set, so a rename/removal was
// SILENT. Two teeth close that:
//   1. every pinned code RENDERS its `[slug]` (a minimal trigger program) → rename /
//      removal / unreachable is red;
//   2. the codes DECLARED in `src/` equal the pinned CODES set → an ADD not reflected
//      here is red (a reviewed diff; a code is add-with-ceremony, never a silent change,
//      and post-flip a rename/removal is a contract break per COMPATIBILITY.md).

use loft::file_access as fa;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

/// THE GOLDEN: the frozen E1 code set + a minimal program that triggers each. Adding /
/// renaming / removing a code must update this array (a reviewed diff).
const CODES: &[(&str, &str)] = &[
    // C207 — a value struct is copied at every call and every read out of a record, so an
    // `operator drop` with no `operator copy` beside it would run once per copy.
    (
        "value-struct-drop-without-copy",
        "value struct Dv { v: integer }\noperator drop(self: Dv) { print(\"d\"); }\nfn main() { d = Dv { v: 1 }; print(\"{d.v}\"); }",
    ),
    // C179 — a write into a value exposed to the host, before its `release`: a release build
    // does not test it, so the host may read stale or moved bytes.
    (
        "exposed-write",
        "struct D { n: integer }\nfn main() { d = D { n: 1 }; expose(1, d); d.n = 2; release(1, d); print(\"{d.n}\"); }",
    ),
    // loft#2570 — a store's `else` on a place discharged with a record (`k[5]?.f = v`): the
    // write always lands, in the fallback when the element is absent, so the arm never runs.
    (
        "else-never-runs",
        "struct Mark { n: integer = 0 }\nfn main() { k: vector<Mark> = []; e = 0; k[5]?.n = 3 else { e = 1 }; print(\"{e}\"); }",
    ),
    // C123 — `both` as a first parameter is deprecated in favour of `self`, which already
    // takes both call spellings; the declaration still compiles and means `self`.
    (
        "both-receiver-deprecated",
        "fn twice(both: integer) -> integer { both * 2 }\nfn main() { print(\"{twice(2)}\"); }",
    ),
    // A match over a plain struct whose arms leave a value out: the null is the rule's answer,
    // the advice says where the hole is.  Every other subject is refused.
    (
        "match-scalar-hole",
        "struct P { on: boolean }\nfn main() { p = P { on: true }; k = match p { P { on: true } => \"on\" }; print(\"{k}\"); }",
    ),
    // @PLN131 — the copy notice is the diagnostic the suggestions work attaches to, so it
    // got the first of this arc's codes. `s` survives the construction, so the copy is
    // avoidable rather than forced.
    (
        "avoidable-copy",
        "struct H { v: vector<integer> }\nfn u(h: H) -> integer { len(h.v) }\n\
         fn main() { s = [1, 2, 3]; h = H { v: s }; n = len(s); print(\"{u(h)} {n}\"); }",
    ),
    // The two API-design advices (@FR-R-Escape): per-call work a `pub` contract forces on
    // every caller and no rewrite can share — a parameter's collection answered by copy, and
    // a heap-owning intermediate built from the parameter and discarded after one value.
    // @PLN130 F8 — a view of a field, the owner reassigned while the view is still written
    // through (a view only READ after the copy reads the same bytes, and is not reported).
    // This code and `view-written-back` name the VIEW model: under the copy rule a bind is a
    // copy of its own (`@C181`) and neither can fire, so their programs open with
    // [`VIEW_MODEL`] and run under `LOFT_NO_COPY_RULE=1`, the switch that keeps that model.
    (
        "view-copied",
        "// view model\nstruct B { n: integer }\nstruct H { b: B, t: integer }\n\
         fn main() { h = H { b: B { n: 3 }, t: 1 }; w = h.b; h = H { b: B { n: 4 }, t: 2 }; \
         w.n = 5; print(\"{w.n} {h.b.n}\"); }",
    ),
    // `@FR-B-View` — a view written back into its own place after the place was written: the
    // write-back copies the new value onto itself.
    (
        "view-written-back",
        "// view model\nstruct B { n: integer }\nstruct H { b: B, t: integer }\n\
         fn main() { h = H { b: B { n: 3 }, t: 1 }; keep = h.b; h.b = B { n: 4 }; h.b = keep; \
         print(\"{h.b.n}\"); }",
    ),
    (
        "api-copies-collection",
        "struct S { v: vector<integer> }\npub fn items(s: S) -> vector<integer> { s.v }\n\
         fn main() { s = S { v: [1, 2] }; print(\"{len(items(s))}\"); }",
    ),
    (
        "api-redoes-per-field",
        "struct D { f: vector<integer> }\nfn dec(x: vector<integer>) -> D { D { f: x } }\n\
         pub fn n(x: vector<integer>) -> integer { len(dec(x).f) }\n\
         fn main() { print(\"{n([1, 2])}\"); }",
    ),
    // @PLN139 stage G — one `H` handed to two containers. The cascade releases what each
    // container owns, so this closes one resource twice; both hand-offs are straight-line,
    // which is the certainty the lint requires.
    (
        "double-move",
        "struct H { id: integer }\noperator drop(self: H) { print(\"{self.id}\"); }\n\
         struct S { h: H }\n\
         fn main() { c = H { id: 1 }; a = S { h: c }; b = S { h: c }; \
         print(\"{a.h.id}{b.h.id}\"); }",
    ),
    // @PLN163 P3 — placing a value the function does NOT own. `c` is a parameter, so the caller
    // still owns what it passed and releases it, and the wrapper would release it again.
    // On by default since this repository's corpus was converted.
    //
    // ⚠ The trigger was `a = H { id: 1 }; b = a` until the owner's 2026-09-17 ruling, and that
    // shape no longer fires: a value the function OWNS now MOVES `(H-Move)`. A pinned trigger is
    // a program whose diagnostic is the contract, so a ruling that narrows the diagnostic
    // retires the trigger with it — this one went silent, and three teeth caught it at once (the
    // slug, the fix and the door). Pick a trigger from the population the rule KEEPS.
    (
        "copy-of-droppable",
        "struct H { id: integer }\noperator drop(self: H) { print(\"{self.id}\"); }\n\
         struct S { h: H }\nfn wrap(c: H) -> S { return S { h: c }; }\n\
         fn main() { s = wrap(H { id: 1 }); print(\"{s.h.id}\"); }",
    ),
    // @PLN163 P3 `(H-Spent)` — a name read after the statement that moved its value.  `a` is
    // this function's own, so `Hold { h: a }` MOVES it, and the read after reads a value the
    // new structure releases.  On by default, as `copy-of-droppable` is.
    (
        "read-after-move",
        "struct H { id: integer }\noperator drop(self: H) { print(\"{self.id}\"); }\n\
         struct Hold { h: H }\n\
         fn main() { a = H { id: 1 }; k = Hold { h: a }; print(\"{a.id}{k.h.id}\"); }",
    ),
    // @PLN107 dead-store lint. `d = s.items` COPIES (C86), so writing `d` cannot reach
    // `s`, and `d` is never read afterwards — the write is lost.
    // @PLN167 C1's refusal, coded with its arc's formal half (D): a text link keeps the kind of
    // place it was first bound to, `(B-Ref-Repoint)` keeping a link's type.
    // `(B-Ref-Alias)`: a binding is a link or a copy, by its spelling; a `&` bind of a live
    // binding that was bound plain would make it both.
    (
        "link-of-a-copy",
        "struct S { n: integer }\nstruct O { s: S }\nfn main() { o = O { s: S { n: 1 } }; x = o.s; x.n = 2; x = &o.s; x.n = 3; print(\"{x.n}\"); }",
    ),
    (
        "text-link-kind",
        "struct O { s: text }\nfn main() { v = \"ab\"; o = O { s: \"cd\" }; t = &v; t = &o.s; \
         print(\"{t}\"); }",
    ),
    // @C186, `(B-Ref-Repoint)` — a record link to a variable re-pointed to a keyed element.
    (
        "record-link-kind",
        "struct S { n: integer, t: text }\nstruct H { h: hash<S[t]> }\nfn main() { x = H { h: [] }; \
         x.h += [S { n: 1, t: \"a\" }]; l = S { n: 2, t: \"l\" }; p = &l; p = &x.h[\"a\"]; \
         print(\"{l.n}\"); }",
    ),
    // @PLN219 — a whole write through a field link inside a loop that drops a sibling subtree:
    // the walk meant `cur = &cur.left`.
    (
        "walk-or-write",
        "struct T { k: integer, left: T?, right: T? }\n\
         fn f(t: T) { c = &t.left; while c != null { c = c.left; } }\n\
         fn main() { t = T { k: 1, left: T { k: 2 } }; f(t); print(\"{t.k}\"); }",
    ),
    (
        "lost-write",
        "struct D { items: vector<integer> }\n\
         fn f(s: D) -> integer { d = s.items; d[0] = 9; return len(s.items); }\n\
         fn main() { s = D { items: [1, 2] }; print(\"{f(s)}\"); }",
    ),
    // @PLN204 — a literal past `i32` in a `#width 32` file, where a plain literal is an `i32`.
    (
        "literal-wider-than-32",
        "#width 32\nfn main() { x = 5000000000; print(\"{x}\"); }",
    ),
    // loft#1600 — a local bound inside a block, read after the block ended (`(B-Scope)`).
    (
        "local-out-of-scope",
        "fn main() { if true { w = 5; } print(\"{w}\"); }",
    ),
    // loft#1955 — a local read on the right-hand side of its own first binding (`(B-Scope)`).
    (
        "read-in-own-binding",
        "fn main() { x: integer = x + 1; print(\"{x}\"); }",
    ),
    // loft#1619 — the body writes the variable the range end read; the loop took it once.
    (
        "loop-source-written",
        "fn main() { m = 3; n = 0; for _ in 0..m { n += 1; m = 10; } print(\"{n} {m}\"); }",
    ),
    (
        "cast-constant-out-of-range",
        "fn main() { x = 1e30 as integer; print(\"{x}\"); }",
    ),
    // Over `MAX_C_ARITY` (32) C parameters — past what a `#c` binding covers on
    // EITHER backend (@PLN128 arc C; it was 12, interpreter-only).
    (
        "c-binding-not-interpretable",
        "fn big(p0: integer, p1: integer, p2: integer, p3: integer, p4: integer, p5: integer, p6: integer, p7: integer, p8: integer, p9: integer, p10: integer, p11: integer, p12: integer, p13: integer, p14: integer, p15: integer, p16: integer, p17: integer, p18: integer, p19: integer, p20: integer, p21: integer, p22: integer, p23: integer, p24: integer, p25: integer, p26: integer, p27: integer, p28: integer, p29: integer, p30: integer, p31: integer, p32: integer) -> integer; \
         #c \"big\" \"int(int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int,int)\"\n\
         fn main() { print(\"{big(1,2,3,4,5,6,7,8,9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,26,27,28,29,30,31,32,33)}\"); }",
    ),
    // loft#2754 — `??` after an unparenthesised `&&`, `||` or comparison coalesces the whole
    // test, which is never null: the precedence trap, refused whatever the default's type.
    (
        "coalesce-of-a-test",
        "fn main() { k = 3; print(\"{k == 1 ?? false}\"); }",
    ),
    // `@FR-E-NullArg` — an ordering with a `τ?` operand: a null orders below every value.
    (
        "ordering-of-a-nullable",
        "fn get() -> integer? { null } fn main() { x = get(); print(\"{x < 3}\"); }",
    ),
    // `@FR-C-Num` — the answer of a whole division becomes a float by itself.
    (
        "fraction-lost",
        "fn main() { h: float = 7 / 2; print(\"{h}\"); }",
    ),
    // `@FR-N-Chain` — a `?` inside the chain answered the absence its `??` asks about.
    (
        "absence-lost",
        "struct P { n: integer } fn main() { v = [P { n: 1 }]; print(\"{v[5]?.n ?? 7}\"); }",
    ),
    (
        "default-as-divisor",
        "fn get() -> integer? { null } fn main() { b = get(); x = 6 / b?; print(\"{x}\"); }",
    ),
    (
        "coalesce-default-type-mismatch",
        "fn main() { n: integer? = null; print(\"{n ?? \\\"x\\\"}\"); }",
    ),
    ("format-unescaped-brace", "fn main() { print(\"a } b\"); }"),
    ("format-unclosed-hole", "fn main() { print(\"a { b\"); }"),
    (
        "shift-amount-out-of-range",
        "fn main() { x = 1 << 100; print(\"{x}\"); }",
    ),
    // @PLN102 arc C step 3 — the STEER itself: a call to a superseded symbol. Coded late
    // (@PLN131 coverage audit) although the two declaration-side lints below had codes from
    // the start — the one a user actually meets was the one without an identity.
    (
        "superseded-call",
        "fn scaled(v: integer, by: integer) -> integer { v * by }\n\
         fn doubled(v: integer) -> integer { scaled(v, 2) }  #superseded \"scaled\"\n\
         fn main() { print(\"{doubled(21)}\"); }",
    ),
    // @PLN102 arc C — a steer that would ship dangling: the named successor does not exist.
    (
        "superseded-unknown-successor",
        "fn old_way(v: integer) -> integer { v + 1 }  #superseded \"no_such_fn\"\n\
         fn main() { print(\"{old_way(1)}\"); }",
    ),
    // The successor exists, but the superseded body never calls it — the steer ships
    // without its fold.
    (
        "superseded-not-folded",
        "fn new_way(v: integer) -> integer { v + 1 }\n\
         fn old_way(v: integer) -> integer { v + 2 }  #superseded \"new_way\"\n\
         fn main() { print(\"{old_way(1)}\"); }",
    ),
    // @C131 — a runtime text parsed as a plain enum.
    (
        "enum-parse-default",
        "enum D { N, E }\n\
         fn main() { t = \"x\"; d = t as D; print(\"{d}\"); }",
    ),
    // @C131 — an enum value cast to a variant it is not proven to hold.
    (
        "variant-cast-default",
        "enum Sh { C { r: integer }, R { w: integer } }\n\
         fn main() { s: Sh = R { w: 1 }; c = s as C; print(\"{c.r}\"); }",
    ),
    (
        "text-parse-may-fail",
        "fn main() { x: integer = \"5\" as integer; print(\"{x}\"); }",
    ),
    // loft#2079 — a parse that can leave a bare enum field without a value, asserted.
    (
        "text-parse-may-leave-a-field-unfilled",
        "enum C { R { c: C }, G { d: C } }\n\
         struct P { c: C, x: integer }\n\
         fn main() { p = \"{{}}\" as P; print(\"{p.x}\"); }",
    ),
    (
        "redundant-coalesce",
        "struct S { a: u8 }\n\
         fn main() { s = S { a: 1 }; print(\"{s.a ?? 0}\"); }",
    ),
    (
        "redundant-default-fallback",
        "struct S { a: u8 }\n\
         fn main() { s = S { a: 1 }; print(\"{s.a?}\"); }",
    ),
    (
        "redundant-present",
        "struct S { a: u8 }\n\
         fn main() { s = S { a: 1 }; print(\"{s.a!}\"); }",
    ),
    (
        "redundant-null-check",
        "struct S { a: u8 }\n\
         fn main() { s = S { a: 1 }; if s.a == null { print(\"n\") } }",
    ),
    (
        "test-not-written",
        "fn main() { v: vector<integer> = [1]; if v { print(\"x\") } }",
    ),
    (
        "dead-assignment",
        "fn main() { x = 1; x = 2; print(\"{x}\"); }",
    ),
    ("never-read", "fn main() { x = 1; print(\"hi\"); }"),
    (
        "upper-case-local",
        "fn main() { FOO = 1; print(\"{FOO}\"); }",
    ),
    (
        "unreachable-code",
        "fn f() -> integer { return 1; return 2 }\n\
         fn main() { print(\"{f()}\"); }",
    ),
    (
        "unreachable-match-arm",
        "enum E { A, B }\n\
         fn main() { e: E = A; match e { A => print(\"a\"), A => print(\"a2\"), B => print(\"b\") } }",
    ),
    ("empty-parallel-block", "fn main() { parallel { } }"),
    (
        "char-slice-byte-bound",
        "fn main() { s = \"ab\"; print(s.char_slice(0, s.find(\"b\") ?? 0)); }",
    ),
    (
        "text-slice-char-bound",
        "fn main() { s = \"ab\"; print(\"{s[0..len(s)]}\"); }",
    ),
    (
        "text-index-char-bound",
        "fn main() { s = \"ab\"; for i in 0..len(s) { print(\"{s[i]}\") } }",
    ),
    (
        "index-bounds-other-vector",
        "fn main() { a = [1]; b = [2]; for i in 0..len(a) { print(\"{b[i]}\") } }",
    ),
    (
        "function-complexity",
        "fn main() {\n\
           x = 0;\n\
           for a in 0..3 { for b in 0..3 { for c in 0..3 { for d in 0..3 { for e in 0..3 {\n\
             if a > 0 { if b > 0 { if c > 0 { if d > 0 { if e > 0 { x += 1 } } } } }\n\
           } } } } }\n\
           print(\"{x}\");\n\
         }",
    ),
    (
        "long-routine",
        // 101 lines from the `fn` line to the `}` that ends the body.
        "fn main() {\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n\n}",
    ),
    ("stale-long-mark", "#long \"once a table\"\nfn main() { }"),
    (
        "loop-without-end",
        "fn main() { s = 1; i = 0; while i < 3 { i += s; } }",
    ),
    (
        "stale-loop-mark",
        "fn main() { n = 0;\n#ends \"three rounds\"\nfor i in 0..3 { n += i; }\nprint(\"{n}\"); }",
    ),
    ("self-compare", "fn main() { n = 3; print(\"{n == n}\"); }"),
    ("self-assign", "fn main() { n = 3; n = n; print(\"{n}\"); }"),
    (
        "dropped-result",
        "fn f() -> integer { 3 }\nfn main() { f(); }",
    ),
    (
        "too-many-parameters",
        "fn f(a: integer, b: integer, c: integer, d: integer, e: integer, g: integer, h: integer, i: integer) -> integer { a+b+c+d+e+g+h+i }\n\
         fn main() { print(\"{f(1,2,3,4,5,6,7,8)}\"); }",
    ),
    (
        "trailing-boolean-parameters",
        "fn f(a: integer, b: boolean, c: boolean) -> integer { if b { a } else if c { a } else { 0 } }\n\
         fn main() { print(\"{f(1,true,false)}\"); }",
    ),
    // C127 — a compound step into a declared narrow range takes the type's default when it
    // does not fit, and nothing at the site says so.  The trigger uses the `u8` spelling
    // because it is the one an author reaches for; the `limit(lo, hi)` spelling is the same
    // range and the same notice (`Parser::compound_range`).
    (
        "narrow-fallback",
        "fn main() { x: u8 = 250; x += 10; print(\"{x}\"); }",
    ),
    (
        "omitted-field-zero",
        "struct S { hover: integer, palette_pick: integer }\n\
         fn main() { s = S { hover: 3 }; print(\"{s.palette_pick}\"); }",
    ),
    (
        "linked-group-double-fill",
        "struct E { k: integer, v: integer }\n\
         struct S { by_k: hash<E[k]>, by_v: sorted<E[v]> }\n\
         fn main() { s = S { by_k: [E { k: 1, v: 10 }], by_v: [E { k: 2, v: 20 }] }; \
         print(\"{len(s.by_k)}\"); }",
    ),
    // The members are declared APART — `tick` sits between them — which is the shape whose
    // author was probably not thinking of the two as one record set.  Written together they
    // are the idiom and stay quiet.
    // loft#2216 — two members of one group of the same kind over the same key: one record set
    // that answers twice what it answers once.
    (
        "linked-group-same-key",
        "struct E { k: integer }\n\
         struct S { a: hash<E[k]>, b: hash<E[k]> }\n\
         fn main() { s = S { }; s.a += [E { k: 1 }]; print(\"{len(s.b)}\"); }",
    ),
    (
        "linked-group-apart",
        "struct E { k: integer }\n\
         struct S { a: vector<E>, tick: integer, b: hash<E[k]> }\n\
         fn main() { s = S { }; s.a += [E { k: 1 }]; print(\"{len(s.b)}\"); }",
    ),
    // @C155 — a text parameter handed anything but itself: the frame cannot be reused, so the
    // tail self-call stays an ordinary call, which a development build stops at 10 000 frames.
    (
        "tail-call-not-jumped",
        "fn build(n: integer, acc: text) -> integer { if n == 0 { len(acc) } else { build(n - 1, acc + \"x\") } }\n\
         fn main() { print(\"{build(3, \"\")}\"); }",
    ),
    // loft#980 — `n` is declared by `Named` only, and the value is an `Anon`; nothing
    // between the two checks the tag, so the read answers `Anon`'s bytes.
    (
        "variant-field-unchecked",
        "enum Node { Named { label: text, n: integer }, Anon { k: integer } }\n\
         fn main() { a: Node = Anon { k: 7 }; print(\"{a.n}\"); }",
    ),
    (
        "needless-reference-parameter",
        "fn f(x: &(integer, integer)) -> integer { x.0 }\n\
         fn main() { v = (1, 2); print(\"{f(&v)}\"); }",
    ),
    (
        "needless-const-parameter",
        "fn f(a: const integer) -> integer { a }\n\
         fn main() { print(\"{f(1)}\"); }",
    ),
    // @C124 — a `const` record handed to a plain record parameter (an error; the code stayed
    // when the rollout warning became one).
    (
        "const-to-plain-parameter",
        "struct S { a: integer }\n\
         fn show(s: S) -> integer { s.a }\n\
         fn f(s: const S) -> integer { show(s) }\n\
         fn main() { print(\"{f(S { a: 1 })}\"); }",
    ),
    // The `&` must be FIELD-MUTATED: a read-only `&` raises an error at the same position,
    // and the pretty renderer's cascade dedup then suppresses the advice this pins.
    (
        "slow-reference-parameter",
        "struct S { a: integer }\n\
         fn f(s: &S) { s.a = 1 }\n\
         fn main() { v = S { a: 0 }; f(v); print(\"{v.a}\"); }",
    ),
    (
        "not-null-deprecated",
        "struct S { a: integer not null }\n\
         fn main() { s = S { a: 1 }; print(\"{s.a}\"); }",
    ),
    (
        "const-reevaluated",
        "fn mk() -> integer { 7 }\n\
         const K = mk();\n\
         fn main() { print(\"{K}\"); }",
    ),
    (
        "digit-separator-grouping",
        "fn main() { x = 1_00; print(\"{x}\"); }",
    ),
    (
        "empty-braces-not-collection",
        "struct S { v: vector<integer> }\n\
         fn main() { s = S { v: {} }; print(\"{len(s.v)}\"); }",
    ),
    (
        "divide-by-constant-zero",
        "fn main() { print(\"{1 / 0}\"); }",
    ),
    (
        "unary-minus-binds-tighter",
        "fn main() { x = 2; print(\"{-x ** 2}\"); }",
    ),
    (
        "read-size-not-type-size",
        "fn main() { f = file(\"loft_trig.bin\"); f#format = LittleEndian; v = f#read(4) as integer; print(\"{v}\"); }",
    ),
    (
        "read-size-not-element-multiple",
        "fn main() { f = file(\"loft_trig.bin\"); f#format = LittleEndian; v = f#read(6) as vector<i32>; print(\"{len(v)}\"); }",
    ),
    (
        "file-write-width",
        "fn main() { f = file(\"loft_trig.bin\"); f#format = LittleEndian; f += 1; }",
    ),
    // @PLN131 — the did-you-mean family. Each already computed its replacement and knew
    // where the name sat; they were reachable only as an LSP quickfix until the fix shape
    // gave them `--explain`, `loft fix`, and — the part that matters — VERIFICATION, which
    // is what turns a Levenshtein guess into a measurement.
    (
        "unknown-function",
        "fn helper(v: integer) -> integer { v }\n\
         fn main() { print(\"{helpr(1)}\"); }",
    ),
    (
        "unknown-field",
        "fn main() { s = \"hi\"; print(\"{s.starts_wit(\\\"h\\\")}\"); }",
    ),
    (
        "unknown-variable",
        "fn main() { value = 1; print(\"{valu}\"); }",
    ),
    // Listed in `NO_MINIMAL_TRIGGER` — pinned so the set stays complete; the program is
    // the closest shape and is not run.
    (
        "missing-return-path",
        "fn f(c: boolean) -> integer not null { if c { return 1 } }\n\
         fn main() { print(\"{f(true)}\"); }",
    ),
    (
        "package-contract-drifted",
        "fn main() { print(\"needs an installed package manifest\"); }",
    ),
    (
        "module-name-shadowed",
        "fn main() { print(\"needs a two-package dependency graph\"); }",
    ),
    (
        "use-circle",
        "fn main() { print(\"needs two files that use each other\"); }",
    ),
    (
        "undeclared-dependency",
        "fn main() { print(\"needs a project manifest and an installed registry package\"); }",
    ),
    (
        "hides-import",
        "fn main() { print(\"needs a library, a wildcard import and an own definition\"); }",
    ),
    (
        "lib-flag-override",
        "fn main() { print(\"needs a pinned library and a --lib directory that provides it\"); }",
    ),
    (
        "unknown-manifest-name",
        "fn main() { print(\"needs a project manifest\"); }",
    ),
    (
        "manifest-name-above-floor",
        "fn main() { print(\"needs a project manifest\"); }",
    ),
    (
        "unknown-dependency",
        "fn main() { print(\"needs a project manifest\"); }",
    ),
    (
        "layout-upgrade-refused",
        "fn main() { print(\"needs a project with a release baseline in layout.lock\"); }",
    ),
    // `@FR-L-Upgrade-Null` — the routine sees the stored null and gives the field nothing.
    (
        "upgrade-null-dropped",
        "struct T { k: integer, i: i32 }\nstruct Old { i: i32? }\n\
         fn upgrade(from: Release, old: Old, item: T) { if from < \"2.0\" { print(\"{old.i}\"); } }\n\
         fn main() { t = T { k: 1, i: 2 }; print(\"{t.i}\"); }",
    ),
    (
        "persist-through-field",
        "struct Inner { k: integer }\n\
         struct Outer { items: hash<Inner[k]> }\n\
         fn main() { o = Outer { items: [] }; store_persist_copy(o.items, \"loft_trig.store\"); }",
    ),
    (
        "shadowed-by-method",
        "fn main() { print(\"needs the same fn in a LIBRARY — in main this is the C95 error\"); }",
    ),
    // `@FR-Op-Std` (C23-R6) — a program's `fn OpLt` is refused for its capitals, naming the
    // `operator` to write.
    (
        "retired-operator-function",
        "value struct D { ms: integer }\nfn OpLt(self: D, other: D) -> boolean { self.ms < other.ms }\n\
         fn main() { a = D { ms: 1 }; print(\"{a.ms}\"); }",
    ),
    // `@FR-Op-Hook` (C23-R1) — a hook in its old spelling is refused where it is written,
    // naming the `operator` to write.
    (
        "hook-written-as-fn",
        "struct H { n: integer }\nfn OpDrop(self: H) { print(\"d{self.n}\"); }\n\
         fn main() { h = H { n: 1 }; print(\"{h.n}\"); }",
    ),
    // `@FR-I-Cursor` (C23-R9) — a cursor's step written as a call is refused, naming `c#next`.
    (
        "step-written-as-call",
        "fn gen() -> iterator<integer> { yield 1; }\n\
         fn main() { g = gen(); a = next(g); print(\"{a}\"); }",
    ),
    // `Disp-Ambiguous` — two definitions take the call and neither is more specific: an
    // integer converts into either `float` or `single` (loft#1925).
    (
        "ambiguous-call",
        "fn f(a: float) -> text { \"F {a}\" }\nfn f(a: single) -> text { \"S {a}\" }\n\
         fn main() { i = 3; print(f(i)); }",
    ),
    // `Disp-Hint` — a name with several definitions types no lambda (loft#1926).
    (
        "untyped-lambda-at-overload-set",
        "fn ap(f: fn(integer) -> integer) -> integer { f(2) }\n\
         fn ap(f: fn(text) -> text) -> text { f(\"a\") }\n\
         fn main() { print(\"{ap(|x| { x })}\"); }",
    ),
    // `@FR-F-Return` (`@C80`) — a braced non-void function with an empty `{ }` body answers the
    // return type's default value silently unless explicitly written.
    (
        "empty-body-return",
        "fn stub() -> float { }\nfn main() { print(\"{stub()}\"); }",
    ),
];

/// @PLN131 — codes with no MINIMAL trigger, each with why.
///
/// A code here is still coded and still documented; what is missing is a one-file program
/// that fires it, so tooth 1 cannot cover it. Listed rather than silently skipped, because
/// "no trigger" and "no code" look identical in a green run.
const NO_MINIMAL_TRIGGER: &[(&str, &str)] = &[
    (
        // Needs a project: a `loft.toml`, a `layout.lock` recorded by an earlier release, and
        // a program whose stored types changed since.  Covered instead by
        // `tests/store_upgrade.rs` (`parser_warns_on_an_upgrade_the_baseline_refuses`).
        "layout-upgrade-refused",
        "requires a project manifest plus the baseline an earlier release recorded",
    ),
    (
        // Needs a package whose manifest records an older tested contract — not expressible
        // as a single source file.
        "package-contract-drifted",
        "requires an installed package manifest",
    ),
    (
        // Gated on the DEPRECATED `not null` return spelling, and the fall-through it warns
        // about is already a hard error ("expected integer, got void on return from block"),
        // which fires first. Reachable only if that error is ever relaxed — worth revisiting
        // rather than deleting, since the warning is the friendlier of the two.
        "missing-return-path",
        "pre-empted by a hard error, and gated on a deprecated spelling",
    ),
    (
        // loft#912 — needs TWO packages, each holding a module file of the same basename,
        // with one depending on the other. A single source file cannot express a
        // dependency graph. Covered instead by `tests/module_name_clash.rs`, which builds
        // the two-package tree and asserts both load orders.
        "module-name-shadowed",
        "requires a two-package dependency graph",
    ),
    (
        // Needs two files.  Covered by `tests/use_tree.rs`.
        "use-circle",
        "requires two files that use each other",
    ),
    (
        // loft#968 — needs a `loft.toml` with no `[dependencies]` AND a package resolving
        // from the registry cache, which is two files plus a private `LOFT_HOME`. A single
        // source file has neither. Covered instead by `tests/undeclared_dependency.rs`,
        // which builds both and pins the declared / undeclared pair.
        "undeclared-dependency",
        "requires a project manifest plus a registry-resolved package",
    ),
    (
        // `@FR-F-Hide` — needs a library and a file that imports it with `*`.  Covered instead by
        // `tests/imports.rs` and the cells under `F-Hide`.
        "hides-import",
        "requires a library whose names a wildcard import brings in",
    ),
    (
        // `@C173` — fires only when a `--lib` directory provides a name the project pins or
        // declares by path, which is a lock or a manifest, a package and a flag.  Covered
        // instead by `tests/lib_flag_override.rs`, which builds them.
        "lib-flag-override",
        "requires a pinned or path-declared library plus a --lib directory providing it",
    ),
    (
        // `@C214` — the three say what is wrong in the program's own `loft.toml`, which a
        // single source file does not have.  Covered instead by `tests/manifest_names.rs`.
        "unknown-manifest-name",
        "requires a project manifest",
    ),
    ("manifest-name-above-floor", "requires a project manifest"),
    (
        "unknown-dependency",
        "requires a project manifest and a registry index",
    ),
    (
        // loft#940 — fires only for a LIBRARY source (@PLN102 C97 module-scoping). The same
        // definition in a single main file is the C95 hard error "Cannot redefine 'clamp'",
        // which pre-empts it, so no one-file program can reach this warning. Covered instead
        // by `tests/imports.rs`, which has the lib-dir harness.
        "shadowed-by-method",
        "fires only in a library source; in main the C95 error pre-empts it",
    ),
];

fn loft_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_loft"))
}
fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// @PLN131 — codes whose fix is BLOCKED, each with what blocks it.
///
/// **Currently empty: every code says what to write instead.** The list stays because the
/// alternative to a listed exception is a silent one — a code that quietly ships without a
/// fix looks exactly like a code that does not need one.  A row earns its place only when
/// the resolution is KNOWN but cannot be offered soundly, and it carries the reason so the
/// next reader can tell whether the blocker still holds.
///
/// The two rows this held were the `superseded-*` pair, blocked because their concept is
/// `#superseded` itself and the feature catalogue had no entry for it — a fix that links
/// nowhere is not finished.  `@F109` cleared that, exactly as `@F106` had for `move`.
const FIX_BLOCKED: &[(&str, &str)] = &[];

/// loft#1003 — codes whose fix is offered as MECHANICAL but carries no machine EDIT, each
/// with what blocks it.
///
/// A mechanical fix is one *"whose meaning is settled by the code alone"*, and that is the
/// tier `loft fix --apply` is allowed to write.  Carrying an `edit` is a SEPARATE fact: it is
/// the span and replacement text, without which `fix_apply::spelled` cannot see the fix at
/// all.  The two are orthogonal, and DIAGNOSTICS.md says so — the tiers "gate who may affirm
/// the condition, not whether a fix is clickable" — but nothing checked the second axis, so
/// eight of seventy-six `Fix` constructions carry an edit and `loft fix` reaches five of the
/// twenty-five codes marked `M`.
///
/// The rows below are the ones that ship an `M` with no edit.  Each is a REVIEWED omission
/// rather than a silence: the same argument `FIX_BLOCKED` makes one level up — a mechanical
/// fix with no edit looks exactly like one that can be applied.  Removing a row is how a code
/// graduates; adding one is a decision, and the reason is what the next reader checks.
///
/// `redundant-coalesce` graduated first (loft#1003), and its old blocker is worth reading
/// because several rows below still give it: *"the diagnostic fires BEFORE the default is
/// parsed, so its end is not yet known at the emit site"*.  That is a reason to spell the edit
/// LATER, not a reason to have none — the notice keeps its own position and
/// `Diagnostics::set_fix_edit` attaches the span once the default has an end.
const EDIT_BLOCKED: &[(&str, &str)] = &[
    (
        "char-slice-byte-bound",
        "the rewrite turns the whole call into an index, spelled `s.char_slice(a, b)` or `char_slice(s, a, b)`; the notice has no span of either",
    ),
    (
        "stale-long-mark",
        "the rewrite deletes the `#long` line, a span the definition does not keep: its markers are kept as what they say, not where",
    ),
    (
        "stale-loop-mark",
        "the rewrite deletes the marker's line above the loop, a span the loop does not keep: a loop marker is kept as what it says, not where",
    ),
    (
        "avoidable-copy",
        "the rewrite drops or moves a whole statement elsewhere in the body, which an edit at the notice's own span cannot spell",
    ),
    (
        "c-binding-not-interpretable",
        "the fix is C the compiler cannot write — an ANSI-C shim taking at most 32 parameters",
    ),
    (
        "redundant-default-fallback",
        "same shape as `redundant-coalesce`: the `?` and what it defaults over are not one span at the emit site",
    ),
    (
        "redundant-present",
        "same shape as `redundant-default-fallback`: the `!` and its operand are not one span at the emit site",
    ),
    (
        "redundant-null-check",
        "deleting a comparison changes the enclosing condition's shape (`a && b` becomes `b`), which is not a span deletion",
    ),
    (
        "upper-case-local",
        "the rename touches every reference, not the declaration alone",
    ),
    (
        "unreachable-code",
        "the span runs to the end of the block, which the emit site has not parsed yet",
    ),
    (
        "unreachable-match-arm",
        "same: the arm's extent is not known where the overlap is detected",
    ),
    (
        "empty-parallel-block",
        "deleting the block removes a statement, so the span includes its terminator",
    ),
    (
        "text-index-char-bound",
        "the cure is a different loop form (`for c in t`), not a substitution",
    ),
    (
        "trailing-boolean-parameters",
        "adding a default touches the declaration's parameter list, and which default is the author's choice",
    ),
    (
        "module-name-shadowed",
        "the cure renames a FILE, which is not an edit to any source span",
    ),
    ("use-circle", "the cure moves definitions to another file"),
    (
        "undeclared-dependency",
        "the cure is running `loft install <pkg>`, which edits the manifest rather than the source",
    ),
    (
        "hides-import",
        "nothing to cure when the own definition was meant; `lib::name` reaches the library's",
    ),
    (
        "lib-flag-override",
        "nothing to cure: it says which copy of a library runs; dropping the `--lib` runs the pinned one",
    ),
    (
        "read-size-not-element-multiple",
        "the replacement is an expression the author must supply (`element_count * <width>`)",
    ),
    (
        "file-write-width",
        "which width is meant is the author's choice, so there is no single replacement",
    ),
];

/// Run `prog` on the interpreter with compact errors (so a typed diagnostic surfaces as
/// its stable `[code]` tag), returning stdout+stderr.
/// The first line of a program that needs the view model (`view-copied`, `view-written-back`).
const VIEW_MODEL: &str = "// view model\n";

/// `LOFT_NO_COPY_RULE=1` for a program that opens with [`VIEW_MODEL`], nothing otherwise.
fn view_model_env(prog: &str) -> Vec<(&'static str, &'static str)> {
    if prog.starts_with(VIEW_MODEL) {
        vec![("LOFT_NO_COPY_RULE", "1")]
    } else {
        Vec::new()
    }
}

fn compact_output(prog: &str) -> String {
    let path = std::env::temp_dir().join(format!("loft_e1_{}.loft", std::process::id()));
    fa::write(&path, prog).unwrap();
    let out = loft::platform::process::harness_command(loft_bin())
        .envs(view_model_env(prog))
        .arg("--interpret")
        .arg(&path)
        .env("LOFT_ERRORS", "compact")
        // @PLN102 case-D's index lint is opt-in, and one pinned code needs it. Harmless
        // elsewhere: it only fires on a loop bounded by another vector's `len`.
        .env("LOFT_LINT_STRICT_INDEX", "1")
        // @PLN163 P3's refusal is on by default.  It reaches only a program that copies a
        // value owning a droppable, so the one other trigger declaring `operator drop`
        // (`double-move`) is the one to watch: its warning is raised before this error, so both
        // still render.
        .env("LOFT_TIMEOUT", "60")
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&path);
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}
/// Run `loft fix` (no `--apply`) over `prog` and return what it printed.
///
/// The probe for loft#1003's gate: `--explain` renders every fix, `loft fix` only the ones
/// carrying an applicable `edit`, and the difference between the two is the whole finding.
/// Writing nothing is the answer for a code it cannot reach, so an empty string is data.
fn fix_output(prog: &str) -> String {
    static NEXT_FIX: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "loft_e1_applic_{}_{}.loft",
        std::process::id(),
        NEXT_FIX.fetch_add(1, Ordering::Relaxed)
    ));
    fa::write(&path, prog).unwrap();
    let out = loft::platform::process::harness_command(loft_bin())
        .envs(view_model_env(prog))
        .arg("fix")
        .arg(&path)
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_LINT_STRICT_INDEX", "1")
        .output()
        .expect("run loft fix");
    let _ = fa::remove_file(&path);
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Run `prog` with `--explain`, in the PRETTY renderer — the only one that carries fix
/// lines (the compact form is a single line by definition).
fn explain_output(prog: &str) -> String {
    // Per-probe unique name: these tests run concurrently in one process, so a
    // pid-only path has two of them writing and deleting the same file — which fails as
    // "no such file", i.e. as a missing fix rather than as the collision it is.
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let path = std::env::temp_dir().join(format!(
        "loft_e1_fix_{}_{}.loft",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    fa::write(&path, prog).unwrap();
    let out = loft::platform::process::harness_command(loft_bin())
        .envs(view_model_env(prog))
        .args(["--interpret", "--check", "--explain"])
        .arg(&path)
        .env("LOFT_NO_CACHE", "1")
        .env("LOFT_LINT_STRICT_INDEX", "1")
        .env("LOFT_TIMEOUT", "60")
        .output()
        .expect("failed to invoke loft binary");
    let _ = fa::remove_file(&path);
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

/// Every `@FNN` door offered anywhere in `out`.
fn doors(out: &str) -> Vec<u32> {
    let mut v = Vec::new();
    for at in match_positions(out, "· @F") {
        let digits: String = out[at..].chars().take_while(char::is_ascii_digit).collect();
        if let Ok(n) = digits.parse() {
            v.push(n);
        }
    }
    v
}

/// @PLN131 ship step 5 — every pinned code says what to write instead.
///
/// The suggestion is the deliverable half of a diagnostic, so a code that only says what is
/// wrong is half-built.  The exceptions are listed rather than tolerated: `FIX_BLOCKED`
/// names each one and what blocks it, which is what stops "no fix yet" from quietly
/// becoming "no fix ever".
/// loft#1003 — a fix advertised MECHANICAL carries an applicable EDIT, or is listed.
///
/// `loft fix` reports a fix only when it spells an `edit`; without one, a mechanical fix is
/// visible to `--explain` and to nothing else — not to `loft fix`, not to `--apply`, not to an
/// editor's quick-fix. That is a second axis the tier does not carry, and it went unchecked, so
/// `loft fix` reaches five of the twenty-five codes marked `M` and can act on no warning-level
/// fix at all.
///
/// This asserts the pair rather than the count: a code whose `--explain` output offers a
/// mechanical fix must be one `loft fix` can name, unless `EDIT_BLOCKED` says what stops it.
/// The probe is `loft fix` itself, not the `Fix` struct, because what matters is the reach a
/// user gets.
// @speed 2.2
#[test]
fn every_mechanical_fix_is_applicable_or_listed() {
    let mut missing: Vec<String> = Vec::new();
    let mut stale: Vec<&str> = Vec::new();
    for (code, prog) in CODES {
        if NO_MINIMAL_TRIGGER.iter().any(|(c, _)| c == code)
            || FIX_BLOCKED.iter().any(|(c, _)| c == code)
        {
            continue;
        }
        // A trigger program often reports MORE than the code it was written for — the
        // double-move probe also raises `avoidable-copy` — so the scan has to be scoped to
        // this code's own block, from its header line to the next diagnostic. Reading the
        // whole output attributes another code's mechanical fix to this one, which is how
        // the first version of this gate failed on a code that was already listed.
        let explained = explain_output(prog);
        let mut in_block = false;
        let mut has_mechanical = false;
        for line in explained.lines() {
            let is_header = line.starts_with("error[")
                || line.starts_with("warning[")
                || line.starts_with("advice[");
            if is_header {
                in_block = line.contains(&format!("[{code}]"));
                continue;
            }
            // A mechanical fix is what `--explain` renders WITHOUT a `needs:` clause.
            if in_block && line.trim_start().starts_with("fix  ") && !line.contains("needs:") {
                has_mechanical = true;
            }
        }
        if !has_mechanical {
            continue;
        }
        let reported = fix_output(prog);
        let blocked = EDIT_BLOCKED.iter().any(|(c, _)| c == code);
        if reported.trim().is_empty() {
            if !blocked {
                missing.push(format!(
                    "`{code}` offers a MECHANICAL fix that `loft fix` cannot name — attach an \
                     `edit` to it, or add a row to EDIT_BLOCKED saying what stops it.\n\
                     --explain said:\n{explained}"
                ));
            }
        } else if blocked {
            stale.push(code);
        }
    }
    assert!(missing.is_empty(), "{}", missing.join("\n\n"));
    assert!(
        stale.is_empty(),
        "these codes are listed in EDIT_BLOCKED but `loft fix` now reports them — drop their \
         rows: {stale:?}"
    );
}

/// loft#1003 — `loft fix` can name, VERIFY and APPLY a warning-level fix.
///
/// The issue's headline was that it could not: seven of the eight fixes carrying a machine
/// edit sat on ERROR codes and the eighth was advice, so `loft fix` reached no warning at
/// all — including `redundant-coalesce`, which is the worked `loft fix` transcript in the
/// @F110 catalogue entry and printed nothing.
///
/// Three claims, because reporting is not applying and one instance is not two:
///   * the fix is REPORTED and `[verified]` — the rewrite really does clear the diagnostic;
///   * applying it leaves a program that still compiles and computes the same answer;
///   * TWO instances both apply.  They used to block each other — verification asked whether
///     ANY diagnostic with this code remained, so whichever fix was applied, the other still
///     answered yes. A file with one redundant `??` is the demo; a file with two is what
///     real code looks like.
#[test]
fn loft_fix_reaches_a_warning_level_fix() {
    const ONE: &str = "struct T1003f { level: u8 }\n\
fn main() { t = T1003f { level: 7 }; s = t.level ?? 9; println(\"{s}\"); }\n";
    let reported = fix_output(ONE);
    assert!(
        reported.contains("delete the `?? <default>`"),
        "`loft fix` must name the redundant-coalesce fix, said:\n{reported}"
    );
    assert!(
        reported.contains("[verified]"),
        "the fix must verify — a reported fix that cannot be applied is the half loft#1003 \
         already had, said:\n{reported}"
    );

    // Two instances, applied for real, then run: the rewrite is only a fix if the program
    // still says `45`.
    const TWO: &str = "struct T1003g { a: u8, b: u8 }\n\
fn main() {\n\
\x20 t = T1003g { a: 4, b: 5 };\n\
\x20 p = t.a ?? 8;\n\
\x20 q = t.b ?? 9;\n\
\x20 println(\"{p}{q}\");\n\
}\n";
    let path = std::env::temp_dir().join(format!("loft_e1_fix1003_{}.loft", std::process::id()));
    fa::write(&path, TWO).unwrap();
    let out = loft::platform::process::harness_command(loft_bin())
        .arg("fix")
        .arg("--apply")
        .arg(&path)
        .env("LOFT_TIMEOUT", "60")
        .output()
        .expect("failed to invoke loft binary");
    let report = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        report.matches("[applied]").count(),
        2,
        "both instances must apply — they used to mask each other, said:\n{report}"
    );
    let rewritten = fa::read_to_string(&path).unwrap();
    assert!(
        !rewritten.contains("??"),
        "both defaults must be gone, got:\n{rewritten}"
    );
    let run = loft::platform::process::harness_command(loft_bin())
        .arg("--interpret")
        .arg(&path)
        .env("LOFT_TIMEOUT", "60")
        .output()
        .expect("failed to invoke loft binary");
    let ran = String::from_utf8_lossy(&run.stdout).into_owned();
    let _ = fa::remove_file(&path);
    assert!(
        ran.contains("45"),
        "the rewritten program must still answer `45`, said:\n{ran}"
    );
}

// @speed 2.2
#[test]
fn every_pinned_code_offers_a_fix() {
    for (code, prog) in CODES {
        // A code with no minimal trigger renders nothing, so there is nothing to read a
        // fix or a door out of. Skipped by NAME, listed with its reason.
        if NO_MINIMAL_TRIGGER.iter().any(|(c, _)| c == code) {
            continue;
        }
        let blocked = FIX_BLOCKED.iter().find(|(c, _)| c == code);
        let out = explain_output(prog);
        let has_fix = out.contains("  fix  ");
        match blocked {
            Some((_, why)) => assert!(
                !has_fix,
                "`{code}` is listed in FIX_BLOCKED ({why}) but now offers a fix — drop its \
                 row from that list.\ngot:\n{out}"
            ),
            None => assert!(
                has_fix,
                "`{code}` renders no fix line under `--explain`. A diagnostic says what is \
                 wrong; a fix says what to write instead, and that is the half a reader \
                 acts on. Attach one with `fix_last`, or add a row to FIX_BLOCKED saying \
                 what blocks it.\nprog: {prog}\ngot:\n{out}"
            ),
        }
    }
}

/// @PLN131 — every door a fix opens onto is a real catalogue entry.
///
/// A door onto nothing is worse than no door, and a fix names its concept precisely so a
/// reader who wants the *why* has somewhere to go.  Checking every offered door (rather
/// than one pinned `@F`) means a renumbered or deleted feature breaks the build on the day
/// it happens, whichever fix pointed at it.
// @speed 2.2
#[test]
fn every_offered_door_resolves_to_a_catalogue_entry() {
    let snapshot =
        fa::read_to_string(root().join("index/features.json")).expect("features snapshot");
    for (code, prog) in CODES {
        // A code with no minimal trigger renders nothing, so there is nothing to read a
        // fix or a door out of. Skipped by NAME, listed with its reason.
        if NO_MINIMAL_TRIGGER.iter().any(|(c, _)| c == code) {
            continue;
        }
        let found_doors = doors(&explain_output(prog));
        for n in &found_doors {
            let listed = snapshot.contains(&format!("\"number\": {n}"))
                || snapshot.contains(&format!("\"number\":{n}"));
            assert!(
                listed,
                "`{code}` offers a fix whose door is `@F{n}`, which is not in the feature \
                 catalogue — a door onto nothing is worse than no door."
            );
        }
        // Per code, not summed across them: a total lets one code's three doors cover
        // another's zero, which is exactly the gap this is meant to catch.
        if !FIX_BLOCKED.iter().any(|(c, _)| c == code) {
            assert!(
                !found_doors.is_empty(),
                "`{code}` offers a fix that names no door. The concept is the handle a \
                 reader searches for; a fix without one has taken the teaching half away."
            );
        }
    }
}

/// Tooth 1 — every pinned code renders its `[slug]` tag.
// @speed 2.5
#[test]
fn every_e1_code_renders_its_slug() {
    for (code, prog) in CODES {
        if NO_MINIMAL_TRIGGER.iter().any(|(c, _)| c == code) {
            continue;
        }
        let out = compact_output(prog);
        assert!(
            out.contains(&format!("[{code}]")),
            "E1 code `{code}` did not render its tag — renamed / removed / unreachable?\n\
             the code is the FROZEN machine handle (@PLN102 E1).\nprog: {prog}\ngot:\n{out}"
        );
    }
}

/// Tooth 2 — the codes DECLARED in `src/` equal the pinned CODES set.
#[test]
fn source_declared_codes_match_the_pinned_set() {
    let declared = scan_source_codes();
    let pinned: BTreeSet<String> = CODES.iter().map(|(c, _)| (*c).to_string()).collect();
    assert_eq!(
        declared, pinned,
        "\nE1 code set drifted between src/ and the pinned CODES list in this file.\n\
         A code is the FROZEN machine handle (@PLN102 E1). On an intentional change: update \
         CODES (+ its trigger). Post-flip an add is a reviewed diff and a rename/removal is \
         a contract break.\n"
    );
}

/// Extract every kebab-slug code literal from the two diagnostic-emit forms across `src/`:
///  · `code = "X"` — the `diagnostic!(… code = "X" …)` macro arm (literal follows directly);
///  · `*_coded(Level::_, "X", …)` — the lexer's `err_coded`/`diagnostic_coded` helpers
///    (the code is the first kebab string literal after the `(`).
fn scan_source_codes() -> BTreeSet<String> {
    let mut files = Vec::new();
    collect_rs(&root().join("src"), &mut files);
    let mut out = BTreeSet::new();
    for f in files {
        let s = fa::read_to_string(&f).unwrap_or_default();
        // form 1 — `code = "X"`
        for at in match_positions(&s, "code = \"") {
            if let Some(lit) = read_to_quote(&s[at..])
                && is_kebab_code(&lit)
            {
                out.insert(lit);
            }
        }
        // form 2 — `*_coded( … "X" …`  (first kebab literal within a bounded window)
        for at in match_positions(&s, "_coded(") {
            let win = &s[at..(at + 200).min(s.len())];
            if let Some(lit) = first_kebab_literal(win) {
                out.insert(lit);
            }
        }
    }
    out
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fa::read_dir(dir) else {
        return;
    };
    for e in rd {
        let p = e.os_spelling();
        if fa::is_dir(&p) {
            collect_rs(&p, out);
        } else if fa::has_extension(&p, "rs") {
            out.push(p);
        }
    }
}

/// Byte offsets just PAST each occurrence of `needle` in `hay`.
fn match_positions(hay: &str, needle: &str) -> Vec<usize> {
    let mut v = Vec::new();
    let mut from = 0;
    while let Some(i) = hay[from..].find(needle) {
        let end = from + i + needle.len();
        v.push(end);
        from = end;
    }
    v
}

/// `s` begins immediately after an opening `"`; return the literal up to the next `"`.
fn read_to_quote(s: &str) -> Option<String> {
    s.find('"').map(|q| s[..q].to_string())
}

/// The first kebab-code string literal appearing in `win`.
fn first_kebab_literal(win: &str) -> Option<String> {
    let mut rest = win;
    while let Some(q) = rest.find('"') {
        let after = &rest[q + 1..];
        if let Some(lit) = read_to_quote(after) {
            if is_kebab_code(&lit) {
                return Some(lit);
            }
            rest = &after[lit.len()..];
        } else {
            break;
        }
    }
    None
}

/// A kebab code = lowercase letters/digits with at least one hyphen, starting with a letter.
fn is_kebab_code(s: &str) -> bool {
    s.contains('-')
        && s.bytes().next().is_some_and(|c| c.is_ascii_lowercase())
        && s.bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

/// @PLN131 — every pinned code has a row in `doc/claude/DIAGNOSTICS.md`.
///
/// A code exists so a reader can look it up; one with nothing to grep to is a dead door,
/// and the index has to land WITH the code rather than after it, or the gap is invisible
/// until someone hits it. This lives beside `CODES` deliberately: the pinned set is already
/// the one home for "which codes exist", so the doc check reads from it instead of running a
/// second scan of `src/` that can disagree with the first.
#[test]
fn every_pinned_code_is_documented() {
    let index = fa::read_to_string(root().join("doc/claude/DIAGNOSTICS.md"))
        .expect("doc/claude/DIAGNOSTICS.md");
    let missing: Vec<&str> = CODES
        .iter()
        .map(|(code, _)| *code)
        .filter(|code| !index.contains(&format!("`{code}`")))
        .collect();
    assert!(
        missing.is_empty(),
        "code(s) with no row in doc/claude/DIAGNOSTICS.md: {}\n\
         A code is the handle a reader searches for — add the row in the same change.",
        missing.join(", ")
    );
}

/// @FR-B-RefType-Return, @PLN232 Q8 — `lost-write` on a value-returning `-> T` accessor offers a
/// conditional fix suggesting `declare 'first's return -> &Enemy` and warning that plain binds
/// become views.
#[test]
fn lost_write_offers_place_return_fix_on_value_accessor() {
    let rendered = explain_output(
        "struct Enemy { hp: integer }\n\
         struct State { enemies: vector<Enemy> }\n\
         fn first(s: State) -> Enemy { s.enemies[0] }\n\
         fn main() {\n\
           s = State { enemies: [Enemy { hp: 10 }] };\n\
           first(s).hp = 5;\n\
         }\n",
    );
    assert!(
        rendered.contains("declare `first`'s return `-> &Enemy`")
            && rendered.contains("views the element instead of copying it"),
        "expected Q8 place-return fix in --explain output, got:\n{rendered}"
    );
}
