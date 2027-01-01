// Copyright (c) 2022-2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

extern crate loft;

use loft::data::Value;

mod testing;

/// @PLN102 arc-E test-hygiene LOCK — the `code!` harness has NO silent-tolerance
/// filter: a fixture that emits a warning it does not `.warning(..)`-assert MUST fail.
/// This guards against re-introducing an `is_runtime_warning`-style tolerance (the one
/// this pass deleted). The probe emits a redundant-`&` warning and asserts nothing, so
/// evaluating it (on `Test` drop) must panic.
#[test]
fn harness_rejects_an_unasserted_warning() {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(|_| {})); // silence the EXPECTED panic
    let outcome = std::panic::catch_unwind(|| {
        // `&S` param mutated by a field write → a redundant-`&` warning; asserting
        // nothing must be a failure now that the tolerance filter is gone.
        let _t = testing::testing_code(
            "struct S { x: integer } fn f(o: &S) { o.x = 1; } fn test() { s = S { x: 0 }; f(s); }",
            "harness_rejects_an_unasserted_warning_probe",
        );
    });
    std::panic::set_hook(prev);
    assert!(
        outcome.is_err(),
        "the harness must FAIL on an unasserted warning — silent tolerance is gone"
    );
}

#[test]
fn wrong_parameter() {
    code!("fn def(i: integer) { }\nfn test() { def(true); }")
        .error("expected integer, got boolean on argument 1 of call to def at wrong_parameter:2:17")
        .warning("Parameter i is never read at wrong_parameter:1:21");
}

#[test]
fn wrong_boolean() {
    code!("enum EType{ Val }\nfn def(t: EType) {}\nfn test() { def(true); }")
        .error("expected EType, got boolean on argument 1 of call to def at wrong_boolean:3:17")
        .warning("Parameter t is never read at wrong_boolean:2:19");
}

#[test]
fn default_arg_type_mismatch() {
    // @PLN102 arc-E E2 Tier-0: a wrong-typed default (`text = 42`) used to reach
    // runtime and SIGSEGV the interpreter (the int used as a text pointer). It
    // must be rejected at DEFINITION, exactly like a call-site argument mismatch.
    code!("fn f(x: text = 42) { print(\"{x}\"); }\nfn test() { f(); }")
        .error("expected text, got integer on default value at default_arg_type_mismatch:1:18");
}

// @PLN101 — a `value struct` is stored inline (no `store_nr` null sentinel), so `<value struct>?`
// has no representation and is rejected.
/// A `value struct` IS nullable, and the way it is nullable is the TAG.
///
/// This asserted the opposite until 2026-09-08.  The refusal reasoned that an inline value has
/// no `store_nr` sentinel — true, and beside the point: that is `@FR-L-Null`'s representation,
/// and an inline slot is governed by `@FR-L-Null-Tag`, whose `__nullable<S>` spends a
/// DISCRIMINANT on absence instead.  Owner ruling: *a `Pt?` implementation is an enum variant of
/// the record so it can be null.*
///
/// The refusal was also enforced at the DECLARATION only, so `(N-Domain)` and `(N-Chain)` minted
/// `P?` anyway and the diagnostic named a type this test forbade the author to write (loft#1471).
#[test]
fn value_struct_is_nullable_through_the_tag() {
    code!(
        "value struct P { x: integer }\n\
         fn probe() -> integer {\n\
         \x20 a: P? = null;\n\
         \x20 b: P? = P { x: 7 };\n\
         \x20 if a == null and b != null { (b ?? P { x: 0 }).x } else { -1 }\n\
         }"
    )
    .expr("probe()")
    .result(Value::Int(7));
}

#[test]
fn unknown_var() {
    code!("fn test() { a == 1 }").error("Unknown variable 'a' at unknown_var:1:13");
}

// A typed declaration that CONSTRUCTS a struct at module scope (`CFG p = P { … };`)
// used to ICE the parser: file scope has no function var table, so the construction
// destination is the `u16::MAX` "no slot" sentinel — which `Function::is_independent`
// indexed out of bounds and `parse_object_field`'s `depending()` asserted on. The
// malformed declaration must yield an ordinary diagnostic, never a panic. (Surfaced
// while probing @PLN116.)
#[test]
fn module_scope_struct_ctor_no_ice() {
    code!("struct P { x: integer }\nCFG p = P { x: 1 };\nfn test() { }")
        .error("Expect token = at module_scope_struct_ctor_no_ice:2:6");
}

/// S1: a misspelled variable name must produce a clear "Unknown variable" diagnostic
/// on the second pass without creating a ghost variable that could cause cascading errors.
#[test]
fn typo_var_name() {
    code!("fn test() { count = 0; cound + 1; }")
        .error("Unknown variable 'cound' — did you mean 'count'? at typo_var_name:1:24")
        .warning("Variable count is never read at typo_var_name:1:20");
}

// ── Plan-07 phase 5 — suggestion paths ──────────────────────────────────────

/// Function-name typo (Levenshtein 1) appends `did you mean` suffix.
/// Wires `Parser::suggest_function_name` at `mod.rs::call`'s
/// "Unknown function" diagnostic.
#[test]
fn p07_suggest_unknown_function() {
    code!(
        "fn double(x: integer) -> integer { x + x }
fn test() { doublet(5); }"
    )
    .error(
        "Unknown function doublet — did you mean 'double'? at p07_suggest_unknown_function:2:13",
    );
}

/// A `match` STATEMENT on a subject whose type is undefined reports that type, and nothing
/// else: its arms lower to nothing, and that nothing must still read as a brace statement, not
/// as an expression owing a `;` after its `}` (zero-trust's plugins met the `;` first).
#[test]
fn a_match_statement_on_an_undefined_type_reports_the_type() {
    code!(
        "fn get() -> Nowhere { 0 }
fn radius() -> integer {
  match get() { Disc { r } => { return r; }, _ => {} }
  0
}
fn test() {}"
    )
    .error(
        "Undefined type Nowhere at a_match_statement_on_an_undefined_type_reports_the_type:1:22",
    );
}

/// Type-name typo (Levenshtein 1) appends `did you mean` suffix.
/// Wires `Data::suggest_type_name` at `parser/mod.rs`'s deferred
/// "Undefined type" emitter.
#[test]
fn p07_suggest_undefined_type() {
    code!(
        "struct Counter { n: integer }
fn build() -> Conter { Counter { n: 0 } }
fn test() {}"
    )
    .error("Undefined type Conter — did you mean 'Counter'? at p07_suggest_undefined_type:2:23");
}

// ── T0.3 — cross-language type-name habits ───────────────────────
//
// A newcomer's first hour is full of `int` / `str` / `bool`.  Edit distance can
// reach NONE of these: `suggest_similar_capped` returns None at <= 3 characters
// (`int`, `str`, `i64`, `f64`) and caps distance at 2, while `bool`->`boolean` is
// 3, `char`->`character` is 5 and `string`->`text` is unrelated.  So the alias
// table in `data::builtin_type_alias` is the whole mechanism for this class.
//
// SUGGESTION ONLY — these names stay undefined.  Making them legal is a language
// question, declined in DESIGN_DECISIONS.md: loft's full-word type names are
// deliberate friction, and since inference means a type is rarely written at all,
// a cheap `int` would invite exactly the pointless annotations the language is
// shaped to discourage.

/// Every row of the cross-language alias table suggests the right loft type.
/// @C103 — `int`/`str`/`bool` are suggested, never legal.  (`i64` and `f64` are legal names,
/// the 64-bit forms of WIDTH32.md, so they are not rows.)
#[test]
fn t03_cross_language_type_aliases_suggest() {
    code!(
        "fn a(x: int) -> integer { 1 }
fn c(x: u64) -> integer { 1 }
fn d(x: long) -> integer { 1 }
fn g(x: double) -> integer { 1 }
fn h(x: f32) -> integer { 1 }
fn i(x: str) -> integer { 1 }
fn j(x: string) -> integer { 1 }
fn k(x: bool) -> integer { 1 }
fn l(x: char) -> integer { 1 }
fn test() {}"
    )
    .error("Undefined type int — did you mean 'integer'? at t03_cross_language_type_aliases_suggest:1:13")
    .error("Undefined type u64 — did you mean 'integer'? at t03_cross_language_type_aliases_suggest:2:13")
    .error("Undefined type long — did you mean 'integer'? at t03_cross_language_type_aliases_suggest:3:14")
    .error("Undefined type double — did you mean 'float'? at t03_cross_language_type_aliases_suggest:4:16")
    .error("Undefined type f32 — did you mean 'single'? at t03_cross_language_type_aliases_suggest:5:13")
    .error("Undefined type str — did you mean 'text'? at t03_cross_language_type_aliases_suggest:6:13")
    .error("Undefined type string — did you mean 'text'? at t03_cross_language_type_aliases_suggest:7:16")
    .error("Undefined type bool — did you mean 'boolean'? at t03_cross_language_type_aliases_suggest:8:14")
    .error("Undefined type char — did you mean 'character'? at t03_cross_language_type_aliases_suggest:9:14");
}

/// The alias table did not cost the edit-distance path: a mistyped BUILTIN now
/// suggests too.  Before T0.3 `suggest_type_name` ranked only user structs/enums,
/// so a typo'd builtin had no candidates at all and suggested nothing.
#[test]
fn t03_mistyped_builtin_suggests() {
    code!(
        "fn a(x: intger) -> integer { 1 }
fn b(x: bolean) -> integer { 1 }
fn c(x: charater) -> integer { 1 }
fn test() {}"
    )
    .error("Undefined type intger — did you mean 'integer'? at t03_mistyped_builtin_suggests:1:16")
    .error("Undefined type bolean — did you mean 'boolean'? at t03_mistyped_builtin_suggests:2:16")
    .error(
        "Undefined type charater — did you mean 'character'? at t03_mistyped_builtin_suggests:3:18",
    );
}

/// An unrelated name still gets NO suggestion — the table must not make the
/// suggester fire on anything that merely looks unfamiliar.
#[test]
fn t03_unrelated_type_gets_no_suggestion() {
    code!("fn a(x: Nonsuch) -> integer { 1 }\nfn test() {}")
        .error("Undefined type Nonsuch at t03_unrelated_type_gets_no_suggestion:1:17");
}

// ── Plan-07 phase 5 anti-suggestion tests ────────────────────────
// Locks in the rule that suggestions DON'T fire when the candidate
// would be misleading.  Pre-fix the variable-suggestion site used
// the uncapped `suggest_similar` (distance ≤ 2) which over-matched
// 1-char names ("did you mean 'x'?" for typo `y`).  Phase-5 fix:
// skip suggestions for ≤1-char names where typos are too ambiguous
// to be meaningful.  Distance/scope filters cover the other cases.

/// Single-letter typo must NOT suggest the other 1-char name —
/// `x` vs `y` is a coin flip; the suggestion would be noise.
#[test]
fn p07_no_suggest_single_letter_typo() {
    code!("fn test() { x = 5; y == 1 }")
        .error("Unknown variable 'y' at p07_no_suggest_single_letter_typo:1:20")
        .warning("Variable x is never read at p07_no_suggest_single_letter_typo:1:16");
}

/// Distant name (`printbar` vs `foo`) must NOT suggest — Levenshtein
/// distance > 2 falls outside `suggest_similar`'s ceiling.
#[test]
fn p07_no_suggest_distant_name() {
    code!("fn test() { foo = 5; printbar == 1 }")
        .error("Unknown variable 'printbar' at p07_no_suggest_distant_name:1:22")
        .warning("Variable foo is never read at p07_no_suggest_distant_name:1:18");
}

/// Variable in a sibling fn must NOT be suggested — the candidate
/// set is function-scoped (`self.vars.iter()` only sees the current
/// fn's locals + arguments).  `cousin` defined in `other()` does not
/// leak into `test()`'s suggestion candidates for typo `cousn`.
#[test]
fn p07_no_suggest_sibling_fn_scope() {
    code!("fn other() { cousin = 99; }\nfn test() { cousn == 1 }")
        .warning("Variable cousin is never read at p07_no_suggest_sibling_fn_scope:1:22")
        .error("Unknown variable 'cousn' at p07_no_suggest_sibling_fn_scope:2:13");
}

// Field-suggestion paths (struct-literal + field-access) and the
// 1-char cap behaviour are end-to-end-validated by
// `quality_6c_unknown_field_without_free_fn_has_no_hint` in
// `tests/issues.rs` (the existing assertion of plain "Unknown field
// Point.z" depends on the length-aware cap suppressing the single-
// char suggestion).  Adding dedicated `p07_suggest_*` tests for
// these cases is blocked by `Variable v has unknown type` cascades
// when an unknown-field expression is bound to a local; those
// cascades are part of the parser's existing error-recovery shape
// and would dominate the suggestion-specific assertion.

#[test]
fn use_before_define() {
    code!("fn test() { if a == 1 { panic(); }; a = 1; }")
        .error("Unknown variable 'a' at use_before_define:1:16");
}

#[test]
fn wrong_text() {
    code!("fn rout(a: integer) -> integer {if a > 4 {return \"a\"} 2}\nfn test() {}")
        .error("expected integer, got text on return at wrong_text:1:51");
}

#[test]
fn empty_return() {
    code!("fn routine(a: integer) -> integer {if a > 4 {return} 1}\nfn test() {}")
        .error("Expect expression after return at empty_return:1:53");
}

/// A binary operator that cannot begin an expression, after an operand that answers
/// nothing, is that operand's: named once at the operator, with the right-hand side read so
/// nothing cascades (it reported "Expect token )" and three errors after it).
#[test]
fn an_operator_after_a_void_call_names_it() {
    code!("fn f(n: integer) { assert(n > 0, \"n\"); }\nfn test() { assert(f(1) == 5, \"x\"); }")
        .error("`==` needs a value on its left, and the expression before it answers nothing at an_operator_after_a_void_call_names_it:2:25");
}

#[test]
fn a_coalesce_after_a_void_call_names_it() {
    code!("fn f(n: integer) { assert(n > 0, \"n\"); }\nfn test() { x = f(1) ?? 3; assert(x == 3, \"x\"); }")
        .error("`??` needs a value on its left, and the expression before it answers nothing at a_coalesce_after_a_void_call_names_it:2:22");
}

#[test]
fn wrong_void() {
    code!("fn rout(a: integer) {if a > 4 {return 12}}\nfn test() {}")
        .error("Expect no expression after return at wrong_void:1:42");
}

#[test]
fn wrong_break() {
    code!("fn test() {break}").error("Cannot break outside a loop at wrong_break:1:18");
}

#[test]
fn wrong_continue() {
    code!("fn test() {continue}").error("Cannot continue outside a loop at wrong_continue:1:21");
}

#[test]
fn double_field_name() {
    code!("fn test(a: integer, b: integer, a: integer) { if a>b {} }")
        .error("Double attribute 'test.a' at double_field_name:1:35");
}

#[test]
fn incorrect_name() {
    code!("type something;\nfn something(a: integer) {}")
        .error("Cannot redefine 'something' (already defined at incorrect_name:1:16) at incorrect_name:2:27")
        .error("Expect type definitions to be in camel case style at incorrect_name:1:16");
}

#[test]
fn wrong_compare() {
    code!("enum EType{ V1 }\nenum Next{ V2 }\nfn test() { EType.V1 == Next.V2; }")
        .error("No matching operator '==' on 'EType' and 'Next' at wrong_compare:3:32");
}

#[test]
fn wrong_plus() {
    code!("fn test() {(1 + \"a\")}")
        .error("No matching operator '+' on 'integer' and 'text' at wrong_plus:1:20");
}

// @PLN102 pre-freeze (E2 Tier-1) — `==`/`!=` between incompatible types used to
// resolve through the boolean TRUTHINESS fallback (both operands coerced to "is
// truthy"), so `5 == "banana"` was `true == true` = **true**.  Reject them at
// compile time — the same "No matching operator" the ordering operators (`<` …)
// already give.  Same-type and numeric (int↔float, int↔char) comparisons and
// `x == null` null-checks stay valid (covered by the script suite).
#[test]
fn cross_type_eq_int_text() {
    code!("fn test() { b = 5 == \"x\"; }")
        .error("No matching operator '==' on 'integer' and 'text' at cross_type_eq_int_text:1:25");
}

#[test]
fn cross_type_eq_bool_text() {
    code!("fn test() { b = true == \"x\"; }")
        .error("No matching operator '==' on 'boolean' and 'text' at cross_type_eq_bool_text:1:28");
}

/// `record#errors` is a `vector<text>`: the comparison with a text that tested the accessor
/// while it was one text is refused, naming both types, and a text local does not take it.
#[test]
fn record_errors_compared_with_a_text_is_refused() {
    code!(
        "struct S { v: integer }\nfn test() { r = S.parse(\"x\"); if r#errors != \"\" { r.v = 1; } }"
    )
    .error("No matching operator '!=' on 'vector<text>' and 'text' at record_errors_compared_with_a_text_is_refused:2:49");
}

#[test]
fn record_errors_into_a_text_local_is_refused() {
    code!(
        "struct S { v: integer }\nfn test() { r = S.parse(\"x\"); e: text = r#errors; r.v = len(e); }"
    )
    .error("Variable 'e' cannot change type from text to vector<text>; use a new variable name or cast with 'as' at record_errors_into_a_text_local_is_refused:2:50");
}

/// A null test narrows a nullable struct-enum as it narrows a nullable struct: inside the
/// guard the value is passed to a non-null parameter without a report, on either side of the
/// test, and outside it the report stands.
#[test]
fn a_null_guard_narrows_a_nullable_struct_enum() {
    code!(
        "enum Sh { Ci { r: integer }, Do { n: integer } }\nfn size(s: Sh) -> integer { match s { Ci { r } => r, Do { n } => n } }\nfn pick(n: integer) -> Sh? { if n > 0 { Ci { r: n } } else { null } }\nfn test() {\n  a = pick(2);\n  x = if a != null { size(a) } else { -1 };\n  y = if a == null { -1 } else { size(a) };\n  assert(x + y == 4, \"narrowed\");\n}"
    );
}

#[test]
fn an_unguarded_nullable_struct_enum_is_still_reported() {
    code!(
        "enum Sh { Ci { r: integer }, Do { n: integer } }\nfn size(s: Sh) -> integer { match s { Ci { r } => r, Do { n } => n } }\nfn pick(n: integer) -> Sh? { if n > 0 { Ci { r: n } } else { null } }\nfn test() {\n  a = pick(2);\n  assert(size(a) == 2, \"unguarded\");\n}"
    )
    .warning("a nullable `Sh?` is stored into parameter 1 of `size` of the non-null type `Sh` — it becomes null there; `a` is `Sh?` — line 5 gives it a value that may be null: make that value non-null there (`!` when it cannot be null, an index loft proves), or test `a` here (`if a == null { … }` makes it `Sh` after) at an_unguarded_nullable_struct_enum_is_still_reported:6:15");
}

/// @C148 — only a record or a vector comes out of a parse, so only those have errors to ask.
#[test]
fn record_errors_of_a_scalar_is_refused() {
    code!("fn test() { n = 5; t = \"x\"; assert(len(n#errors) + len(t#errors) == 0, \"m\"); }")
        .error("`n#errors` asks a parsed record or vector for the errors of its parse, and `n` is integer at record_errors_of_a_scalar_is_refused:1:49")
        .error("`t#errors` asks a parsed record or vector for the errors of its parse, and `t` is text at record_errors_of_a_scalar_is_refused:1:65");
}

/// The test that asked "were there errors?" of the text says nothing of a list, so it is refused
/// and names the test to write.
#[test]
fn record_errors_as_a_condition_is_reported() {
    code!(
        "struct S { v: integer }\nfn test() { r = S.parse(\"x\"); if r#errors { r.v = 1; } }"
    )
    .error("`if` needs a `boolean`, and this is a value of type `vector<text>`, which becomes one by itself only with a `?` in its type — write the test: `len(x) > 0` at record_errors_as_a_condition_is_reported:2:34");
}

#[test]
fn cross_type_ne_int_text() {
    code!("fn test() { b = 5 != \"x\"; }")
        .error("No matching operator '!=' on 'integer' and 'text' at cross_type_ne_int_text:1:25");
}

#[test]
fn cross_type_eq_bool_float() {
    code!("fn test() { b = true == 5.0; }").error(
        "No matching operator '==' on 'boolean' and 'float' at cross_type_eq_bool_float:1:28",
    );
}

// @PLN102 pre-freeze (E2 Tier-1) — an enum vs a raw integer coerced the enum to
// its INTERNAL +1-biased discriminant, so `Color.Green == 1` leaked the encoding
// and read a confusing `false` (Green's disc is 2).  Reject it like every other
// cross-type compare; `enum == enum` and `enum == null` are unaffected.
#[test]
fn cross_type_eq_enum_int() {
    code!("enum Color { Red, Green, Blue }\nfn test() { c = Color.Green; b = c == 1; }")
        .error("No matching operator '==' on 'Color' and 'integer' \
                — a `Color` is an enum, not a number: write `as integer` for its variant number (the first variant is 1) at cross_type_eq_enum_int:2:40")
        .warning("Variable b is never read at cross_type_eq_enum_int:2:33");
}

#[test]
fn cross_type_ne_int_enum() {
    code!("enum Color { Red, Green, Blue }\nfn test() { c = Color.Green; b = 0 != c; }")
        .error("No matching operator '!=' on 'integer' and 'Color' — a `Color` is an enum, not a number: write `as integer` for its variant number (the first variant is 1) at cross_type_ne_int_enum:2:40")
        .warning("Variable b is never read at cross_type_ne_int_enum:2:33");
}

// @PLN102 — a value-enum vector has no wired per-element null slot, so a `null`
// element in a `vector<Color?>` literal stays rejected even though a nullable-enum
// VARIABLE's `= null` now converts to the typed null (parse_errors is the guard so
// the scalar fix doesn't silently enable the unwired vector form).
//
// ⚠ What this cell pins is the DENSE refusal, and the `?` in the snippet does not make it
// nullable HERE.  `code!` parses against the cached stdlib `Data`, so the source is
// `STD_SOURCE`, and `e2_rewrite_enabled` is `source != STD_SOURCE` — the nullable-element
// rewrite is off for every harness snippet, exactly as it is off inside the stdlib itself
// (whose `#rust` bodies write the dense ABI).  A USER file or a library gets the rewrite and
// the same two lines run: loft#1416 wired the value-enum element, and
// `tests/scripts/1416-a-value-enum-element-may-be-absent.loft` is where that behaviour is
// pinned.  So this stays a refusal cell, and the cure line it pins is the one #1416 added.
#[test]
fn null_element_in_value_enum_vector_rejected() {
    code!("enum Color { Red, Green, Blue }\nfn test() { v: vector<Color?> = [Color.Red, null]; }")
        .error("cannot store null elements in a vector<Color> (would lose precision); declare the element nullable (`vector<Color?>`), or cast each element explicitly with 'as Color' at null_element_in_value_enum_vector_rejected:2:50");
}

// @PLN102 arc-E E2 (B) — a STATICALLY out-of-range constant operation is a
// COMPILE error (owner ruling 2026-07-19), not a silent null.  The runtime
// still nulls a *dynamic* out-of-range value (C80/C85) and the `?? d` / checked
// `as τ?` escapes stay valid (see tests/scripts/pln102-const-out-of-range.loft);
// only the BARE constant the developer can SEE is wrong is rejected.  These
// diagnostics carry E1 codes (`[shift-amount-out-of-range]` /
// `[cast-constant-out-of-range]`); the harness strips the tag before matching,
// so the pinned prose is the improvable text, the code is the stable handle.
#[test]
fn pln102_const_shift_over_range() {
    code!("fn test() { x = 1 << 100; }")
        .error("shift by 100 is out of the valid range 0..=63 — a constant out-of-range shift has no defined result at pln102_const_shift_over_range:1:26")
        .warning("Variable x is never read at pln102_const_shift_over_range:1:16");
}

#[test]
fn pln102_const_shift_negative() {
    code!("fn test() { x = 1 << -1; }")
        .error("shift by -1 is out of the valid range 0..=63 — a constant out-of-range shift has no defined result at pln102_const_shift_negative:1:25")
        .warning("Variable x is never read at pln102_const_shift_negative:1:16");
}

#[test]
fn pln102_const_cast_over_range() {
    code!("fn test() { x = 1e30 as integer; }")
        .error("the constant 1000000000000000000000000000000 is out of range for `integer` — a bare cast asserts the value fits at pln102_const_cast_over_range:1:33")
        .warning("Variable x is never read at pln102_const_cast_over_range:1:16");
}

// @PLN102 arc-E — `τ? ?? d` where the default `d` is NOT assignable to `τ` was unsound:
// the interpreter reinterpreted one representation as the other (SIGSEGV for `ref? ?? int`,
// silent corruption for `int? ?? float` / `int? ?? text`), while `--native` rejected it at
// rustc (E0308) — a backend divergence. Now a clean compile error on BOTH backends
// (qq-type-mismatch-fix.md). Assignability is ONE-directional: `float? ?? int` (int widens)
// stays valid, exercised by the script suite.
#[test]
fn qq_coalesce_ref_default_mismatch() {
    code!("struct Row { v: integer } fn test() { o: Row? = null; b = o ?? -1; }")
        .error("`??` default of type `integer` is not assignable to `Row` — a default must be usable where the value's type is expected at qq_coalesce_ref_default_mismatch:1:67")
        .warning("Variable b is never read at qq_coalesce_ref_default_mismatch:1:58");
}

#[test]
fn qq_coalesce_numeric_default_mismatch() {
    code!("fn test() { n: integer? = null; b = n ?? 2.5; }")
        .error("`??` default of type `float` is not assignable to `integer` — a default must be usable where the value's type is expected at qq_coalesce_numeric_default_mismatch:1:46")
        .warning("Variable b is never read at qq_coalesce_numeric_default_mismatch:1:36");
}

// A `boolean` default after a comparison is precedence, not a wrong value: `??` binds looser
// than `==`, so `n ?? -1 == 3` defaults to `-1 == 3`.  The message says so and names the
// parenthesised spelling.
#[test]
fn qq_coalesce_default_that_is_a_comparison_names_the_precedence() {
    code!("fn test() { n: integer? = null; assert(n ?? -1 == 3, \"x\"); }")
        .error("`??` default of type `boolean` is not assignable to `integer` — `??` binds looser than a comparison, `&&` and `||`, so the default here is the whole test after it; parenthesise the coalesce: `(x ?? d) == y` at qq_coalesce_default_that_is_a_comparison_names_the_precedence:1:53");
}

// A syntax error that stops the parse before a type's declaration is the one error: the type
// named above it, declared below, is not reported undefined as well — that report, with a cure
// aimed at the imports, sent the reader to the wrong file (`typedef::files_with_errors`).
#[test]
fn a_type_declared_below_a_syntax_error_is_not_reported_undefined() {
    code!("fn f() -> integer { w: Later? = null; if w == null { 1 } else { 2 } }\nfn g( { }\nstruct Later { a: integer }")
        .error("Expect attribute at a_type_declared_below_a_syntax_error_is_not_reported_undefined:2:8")
        .error("Syntax error: unexpected '{' at a_type_declared_below_a_syntax_error_is_not_reported_undefined:2:8");
}

// An error that does not stop the parse hides nothing below it: a type cycle and an undefined
// type in one file are both reported (`typedef::files_stopped_early` names only the files a
// syntax error stopped short of their end).
#[test]
fn an_error_that_does_not_stop_the_parse_leaves_an_undefined_type_reported() {
    code!("struct PENode { val: integer, next: PENode }\nfn f(v: V) -> V { v }")
        .error("`PENode.next: PENode` makes every PENode contain another PENode — make it `PENode?` at an_error_that_does_not_stop_the_parse_leaves_an_undefined_type_reported:1:16")
        .error("Undefined type V at an_error_that_does_not_stop_the_parse_leaves_an_undefined_type_reported:2:11");
}

#[test]
fn qq_coalesce_crosstype_default_mismatch() {
    code!("fn test() { n: integer? = null; b = n ?? \"x\"; }")
        .error("`??` default of type `text` is not assignable to `integer` — a default must be usable where the value's type is expected at qq_coalesce_crosstype_default_mismatch:1:46")
        .warning("Variable b is never read at qq_coalesce_crosstype_default_mismatch:1:36");
}

#[test]
fn wrong_if() {
    code!("fn test() {if 1 > 0 { 2 } else {\"a\"}\n}")
        .error("expected integer, got text on else at wrong_if:1:34");
}

#[test]
fn wrong_assign() {
    code!("enum EType { V1 }\nfn test() {a = 1; a = EType.V1 }")
        .error("Variable 'a' cannot change type from integer to EType; use a new variable name or cast with 'as' at wrong_assign:2:33");
}

#[test]
fn mixed_enums() {
    code!("enum E1 { V1 }\nenum E2 { V2 }\nfn a(v: E2) -> E2 { v }\nfn test() { _ = a(E1.V1) }")
        .error("expected E2, got E1 on argument 1 of call to a at mixed_enums:4:19");
}

#[test]
fn wrong_cast() {
    code!("enum E1 { V1 }\nfn test() { E1.V1 as float }")
        .error("Unknown cast from E1 to float at wrong_cast:2:29");
}

/// `@FR-B-RefType-OfVar` — a struct field holds a value, so a `&` field type is refused by
/// name, not as the punctuation cascade it was (*"Attribute f needs type or definition"*).
/// The other positions (a return, an element, a tuple member) are
/// `tests/scripts/a-link-type-outside-a-variable-is-refused.loft`.
#[test]
fn link_field_type() {
    code!("struct Bad { f: &integer }\nfn test() { }").error(
        "`&` marks a variable, a parameter or a return type as a link to a place \
         (`fn f(x: &T) -> &T`, `x = &a`); a field, an element or a tuple member holds a value \
         and cannot be a link — drop the `&` (a field that points into another store is \
         `reference<T>`) at link_field_type:1:25",
    );
}

#[test]
fn field_type() {
    code!("struct Rec { v: u8 }\nfn test() { r = Rec { v: \"a\" }; assert(\"{r}\" == \"{{v:\\\"a\\\"}}\", \"Object\"); }")
        .error("Cannot assign text to field Rec.v of type u8 at field_type:2:31");
}

#[test]
fn key_field() {
    code!(
        "struct Rec { n: text, v: u16 }
struct Coll { d: vector<Rec>, h: hash<Rec[n]> }
fn test() {
  s = Coll { d:[Rec {n: \"a\", v:12} ] };
  s.d[0].v = 13;
  s.d[0].n = \"b\";
}"
    )
    .error("Cannot write to key field Rec.n create a record instead at key_field:6:18");
}

#[test]
fn undefined() {
    code!("fn test(v: V) -> V { v }").error("Undefined type V at undefined:1:14");
}

#[test]
fn undefined_return() {
    code!("fn test(v: integer) -> V { v }").error("Undefined type V at undefined_return:1:27");
}

#[test]
fn undefined_as() {
    code!("fn test(v: integer) -> integer { v as V }")
        .error("Undefined type V at undefined_as:1:42");
}

#[test]
fn undefined_enum() {
    // V2 is undefined here — used as a stand-in to trigger the "unknown variable"
    // diagnostic.  `v > V2` matches no operator (a plain enum is no integer,
    // `@FR-Op-EnumNum`), so the placeholder local the parser made for `V2` never reaches the
    // code and the UPPER_CASE sweep says nothing about it — as in `unknown_sizeof` below.
    code!("enum E1 { V1 }\nfn test(v: E1) -> boolean { v > V2 }")
        .error("Unknown variable 'V2' — did you mean 'v'? at undefined_enum:2:33");
}

#[test]
fn unknown_sizeof() {
    // Nearly the shape of undefined_enum — `C` is undeclared, so the parser synthesises a
    // placeholder local for it.  The difference is that `sizeof` errors out before the
    // placeholder reaches the body, so nothing in the emitted code names it, and the
    // UPPER_CASE sweep no longer speaks about it (loft#921): the advice says "this is a
    // local variable", and a name that never became one is exactly what it must not claim.
    // The two errors below are the whole diagnosis of this line.
    code!("fn test() { sizeof(C); }")
        .error("Expect a variable or type after sizeof at unknown_sizeof:1:22")
        .error("Unknown variable 'C' at unknown_sizeof:1:20");
}

#[test]
fn index_non_indexable() {
    code!("fn test() { v = 5; v[1]; }").error(
        "a value of type integer cannot be indexed: `[…]` belongs to vector, text and the keyed \
         collections at index_non_indexable:1:23",
    );
}

/// A target of type `null` is no place to store into: one error that says so, not a refusal
/// naming a "field of type null" the program does not have.
#[test]
fn assign_to_null_is_not_a_place() {
    code!("fn test() { null = \"x\"; }").error(
        "the left side of `=` is not a place: it is a value of type null, so nothing can be \
         stored into it — assign to a variable or a field at assign_to_null_is_not_a_place:1:23",
    );
}

#[test]
fn fn_name_as_param_type() {
    code!("fn helper() {}\nfn test(v: helper) {}")
        .error("Undefined type helper at fn_name_as_param_type:2:19");
}

#[test]
fn fn_name_as_typedef() {
    code!("fn helper() {}\ntype Alias = helper;\nfn test() { 1 }")
        .error("Undefined type helper at fn_name_as_typedef:2:21");
}

#[test]
fn a_method_one_variant_has_says_nothing_until_called_through_the_enum() {
    // @PLN162 D-disp-1 — `area` only for `Circle` is a method of `Circle`: a call on a value
    // held at the variant is a direct call and complete as written, so nothing is reported.
    // It used to warn at `Rect`'s declaration whether or not anything dispatched.  This
    // harness fails on any diagnostic the fixture does not assert, so the old warning coming
    // back goes red here.
    code!(
        "enum Shape {\n    Circle { r: float },\n    Rect { w: float, h: float }\n}\nfn area(self: Circle) -> float { self.r * self.r }\nfn test() { c = Circle { r: 2.0 }; _ = c.area(); }"
    );
}

#[test]
fn a_call_through_the_enum_missing_a_variant_is_refused() {
    // @PLN162 `Disp-Exhaustive`, D-disp-1 — a call on a value held at the ENUM is the `match`
    // the synthesised dispatcher stands for, and `Rect` has no arm: refused at the call, in
    // `M-Exhaust`'s shape, on both spellings.  It compiled with a warning and answered the
    // return type's empty value at run time.
    code!(
        "enum Shape {\n    Circle { r: float },\n    Rect { w: float, h: float }\n}\nfn area(self: Circle) -> float { self.r * self.r }\nfn test() { s: Shape = Circle { r: 1.0 }; _ = s.area(); _ = area(s); }"
    )
    .error("call of `area` on `Shape` is not exhaustive — missing: Rect; add `fn area(self: …)` for each missing variant, or a fallback `fn area(self: Shape)` that every variant without one reaches at a_call_through_the_enum_missing_a_variant_is_refused:6:56")
    .error("call of `area` on `Shape` is not exhaustive — missing: Rect; add `fn area(self: …)` for each missing variant, or a fallback `fn area(self: Shape)` that every variant without one reaches at a_call_through_the_enum_missing_a_variant_is_refused:6:69");
}

#[test]
fn nullable_receiver_implements_its_variant() {
    // loft#1427 — a `self: Sq?` receiver IS an implementation of `Sq` (`@FR-F-Recv`), so the
    // refusal must name only the variant that has none.  Asked bare, the scan reported `Sq`
    // too — for an implementation written three lines above it.
    //
    // Measured against e9f45817 in the cached falsify worktree (as the warning it was then):
    // FAILS there with *"Found 'Warning: no implementation of 'ar' for variant 'Sq''
    // Expected ''"*.  Worth the check rather than assuming — a `code!` snippet parses as
    // STDLIB source, so a feature gated on `source != STD_SOURCE` is inert inside one
    // (TESTING.md § The `Test` struct).  The dispatcher scan is not one of those.
    code!(
        "enum Sh {\n    Ci { r: integer },\n    Sq { s: integer },\n    Tr { t: integer }\n}\nfn ar(self: Ci) -> integer { self.r }\nfn ar(self: Sq?) -> integer { if self == null { 0 } else { self.s } }\nfn test() { s: Sh = Ci { r: 1 }; _ = s.ar(); }"
    )
    .error("call of `ar` on `Sh` is not exhaustive — missing: Tr; add `fn ar(self: …)` for each missing variant, or a fallback `fn ar(self: Sh)` that every variant without one reaches at nullable_receiver_implements_its_variant:8:45");
}

#[test]
fn a_compound_operator_no_overload_takes_is_refused() {
    // loft#1819 — a compound assignment resolves its operator on the place's type and the
    // right side's OWN type, so a right side no overload takes is refused naming both, the
    // operator as written, and the `operator` method that would take it.
    code!(
        "struct V { x: integer }\noperator minus(self: V, o: integer) -> V { V { x: self.x - o } }\nfn test() { a = V { x: 5 }; a -= \"t\"; assert(a.x == 5, \"u\"); }"
    )
    .error("No matching operator '-=' on 'V' and 'text'; declare `operator minus(self: V, other: text) -> …` at a_compound_operator_no_overload_takes_is_refused:3:37");
}

#[test]
fn an_operator_no_overload_takes_is_refused() {
    // loft#1817 — an operator reaches every member of its overload set (`@FR-F-Recv`), and a
    // second operand NO member takes is still refused naming both operand types, in either
    // declaration order.
    code!(
        "struct V { x: integer }\noperator minus(self: V, o: V) -> V { V { x: self.x - o.x } }\noperator minus(self: V, o: integer) -> V { V { x: self.x - o } }\nstruct W { x: integer }\noperator minus(self: W, o: integer) -> W { W { x: self.x - o } }\noperator minus(self: W, o: W) -> W { W { x: self.x - o.x } }\nfn test() { a = V { x: 1 }; b = a - \"t\"; c = W { x: 1 }; d = c - \"t\"; }"
    )
    .error("No matching operator '-' on 'V' and 'text'; declare `operator minus(self: V, other: text) -> …` at an_operator_no_overload_takes_is_refused:7:40")
    .error("No matching operator '-' on 'W' and 'text'; declare `operator minus(self: W, other: text) -> …` at an_operator_no_overload_takes_is_refused:7:69")
    // (A use on the program's own type is judged on the second pass, `@FR-Op-Back`, whose lints
    // stand beside its errors.)
    .warning("Variable b is never read at an_operator_no_overload_takes_is_refused:7:32")
    .warning("Variable d is never read at an_operator_no_overload_takes_is_refused:7:61");
}

#[test]
fn an_operator_at_an_arity_its_type_lacks_is_refused() {
    // loft#1794, C132 — a form is reached at its own arity only.  `a - b` on a type whose
    // `minus` is a receiver-only plain method names the binary `operator minus` to declare,
    // and `-c` on a type with only a binary `operator minus` names `operator negate`.
    code!(
        "struct Un { x: integer }\nfn minus(self: Un) -> Un { Un { x: 0 - self.x } }\nstruct Bi { x: integer }\noperator minus(self: Bi, o: Bi) -> Bi { Bi { x: self.x - o.x } }\nfn test() { a = Un { x: 3 }; b = Un { x: 1 }; d = a - b; c = Bi { x: 2 }; e = -c; }"
    )
    .error("No matching operator '-' on 'Un' and 'Un'; declare `operator minus(self: Un, other: Un) -> …` at an_operator_at_an_arity_its_type_lacks_is_refused:5:56")
    .error("No matching operator '-' on 'Bi'; declare `operator negate(self: Bi) -> …` at an_operator_at_an_arity_its_type_lacks_is_refused:5:81")
    .warning("Variable d is never read at an_operator_at_an_arity_its_type_lacks_is_refused:5:50")
    .warning("Variable e is never read at an_operator_at_an_arity_its_type_lacks_is_refused:5:78");
}

#[test]
fn a_prefix_operator_refusal_names_the_token_written() {
    // loft#1807 — `-x`, `!x` and `~x` resolve the internal `Min`, `Not` and `BitNot`; a refusal
    // names the token.  Measured against ec35ee1de: FAILS there with *"generic type T:
    // operator 'Min' requires a concrete type"*.
    code!("fn neg<T: Subtractable>(x: T) -> T { -x }\nfn bn<T: Subtractable>(x: T) -> T { ~x }")
        .error("generic type T: operator '-' needs the bound `Numeric`; add it to the bounds of T at a_prefix_operator_refusal_names_the_token_written:1:41")
        .error("generic type T: operator '~' requires a concrete type at a_prefix_operator_refusal_names_the_token_written:2:40");
}

#[test]
fn a_method_call_over_an_uncovered_pair_is_refused_once_like_the_call() {
    // loft#1780 — `a.hits(b)` and `hits(a, b)` are one call (`@FR-F-Recv`): over a `self` set
    // that dispatches past its receiver and misses the (Rd, Rd) pair, BOTH spellings are
    // refused with the one `Disp-Exhaustive` message naming that pair and every declared
    // definition — the lone `Rd` definition included — and nothing after it.  Before, @F20
    // built a one-arm-per-variant dispatcher from the definitions' later parameters and
    // refused the set as "cannot be dispatched", naming a parameter every definition has.
    //
    // Measured against ec35ee1de: FAILS there with *"`hits` cannot be dispatched on `Sh`: this
    // implementation takes `b`, which the other variants' implementations do not …"*.
    code!(
        "enum Sh {\n    Ci { r: integer },\n    Rd { w: integer }\n}\nfn hits(self: Ci, b: Ci) -> integer { self.r + b.r }\nfn hits(self: Ci, b: Rd) -> integer { self.r + b.w }\nfn hits(self: Rd, b: Ci) -> integer { self.w + b.r }\nfn test() { a: Sh = Ci { r: 1 }; b: Sh = Rd { w: 2 }; a.hits(b); hits(a, b); }"
    )
    .error("`hits(Sh, Sh)` has no definition for the pair (Rd, Rd) — declared: hits(Ci, Ci), hits(Ci, Rd), hits(Rd, Ci); add one, or a definition at the enum at a_method_call_over_an_uncovered_pair_is_refused_once_like_the_call:8:65")
    .error("`hits(Sh, Sh)` has no definition for the pair (Rd, Rd) — declared: hits(Ci, Ci), hits(Ci, Rd), hits(Rd, Ci); add one, or a definition at the enum at a_method_call_over_an_uncovered_pair_is_refused_once_like_the_call:8:77");
}

#[test]
fn a_second_method_gets_its_own_missing_variant_refusal() {
    // loft#1435 — the dispatcher scan is keyed by the enum AND the method name, so coverage
    // is asked per method.  Keyed by the enum alone, `Sq` implementing `ar` silenced the
    // report about `per`, which it does not implement.  `s.ar()` through the enum is covered
    // and says nothing; `s.per()` is refused naming `Sq`.
    //
    // Measured against e9f45817 (as the warning it was then): FAILS there with *"Found ''
    // Expected 'Warning: no implementation of 'per' for variant 'Sq''"*.
    code!(
        "enum Sh {\n    Ci { r: integer },\n    Sq { s: integer }\n}\nfn ar(self: Ci) -> integer { self.r }\nfn ar(self: Sq) -> integer { self.s }\nfn per(self: Ci) -> integer { self.r * 2 }\nfn test() { s: Sh = Ci { r: 1 }; _ = s.ar(); _ = s.per(); }"
    )
    .error("call of `per` on `Sh` is not exhaustive — missing: Sq; add `fn per(self: …)` for each missing variant, or a fallback `fn per(self: Sh)` that every variant without one reaches at a_second_method_gets_its_own_missing_variant_refusal:8:58");
}

#[test]
fn a_nullable_variant_method_beside_an_enum_level_one_is_ambiguous() {
    // @PLN162 `Disp-Specific` — `self: Fi?` widens the variant's NULLABILITY and `self: En`
    // widens the variant to its ENUM: two abstractions of different kinds, incomparable, so a
    // `Fi` held at the enum is taken by both and nothing ranks them.  The same pair of FREE
    // definitions is refused the same way; before the two spellings were one set, the method
    // spelling answered the enum-level body in silence.
    code!(
        "enum En {\n    Fi { n: integer },\n    Cr { n: integer }\n}\nfn kd(self: Fi?) -> integer { 1 }\nfn kd(self: En) -> integer { self.n }\nfn test() { f: En = Fi { n: 1 }; f.kd(); }"
    )
    .error("`kd(En)` is ambiguous at (Fi) — that variant is taken by kd(Fi?) and kd(En) and nothing ranks them; give the call the arguments that pick one, or drop one definition at a_nullable_variant_method_beside_an_enum_level_one_is_ambiguous:7:41");
}

#[test]
fn a_dispatch_whose_definitions_return_different_types_is_refused() {
    // @PLN162, DESIGN.md Q4 where it cannot stay open — a call decided by the runtime variant is
    // ONE synthesised function with one return type.  `val(Fi) -> integer` beside
    // `val(En) -> text` read the text through the integer's frame on the interpreter and did not
    // compile on `--native`.
    code!(
        "enum En {\n    Fi { n: integer },\n    Cr { n: integer }\n}\nfn val(f: Fi) -> integer { f.n }\nfn val(e: En) -> text { \"e{e.n}\" }\nfn test() { e: En = Fi { n: 1 }; _ = val(e); }"
    )
    .error("`val(En)` is decided by the runtime variant, but its definitions return different types — val(Fi) -> integer and val(En) -> text; give them one return type, or call with a value held at the variant at a_dispatch_whose_definitions_return_different_types_is_refused:7:45");
}

#[test]
fn a_variant_dispatch_whose_implementations_return_different_types_is_refused() {
    // The same question for @F20's synthesised dispatcher, which chose between `val(self: Fi)
    // -> integer` and `val(self: Cr) -> text` under the first implementation's return type.
    code!(
        "enum En {\n    Fi { n: integer },\n    Cr { n: integer }\n}\nfn val(self: Fi) -> integer { self.n }\nfn val(self: Cr) -> text { \"c{self.n}\" }\nfn test() { e: En = Fi { n: 1 }; _ = e.val(); }"
    )
    .error("call of `val` on `En` is decided by the runtime variant, but its implementations return different types — val(Fi) -> integer and val(Cr) -> text; give them one return type, or call it on a value held at the variant at a_variant_dispatch_whose_implementations_return_different_types_is_refused:7:46");
}

#[test]
fn static_overloads_may_return_different_types() {
    // The control: a static call reaches ONE definition, so overloads of a name that disagree on
    // their return type are not the dispatch question and compile without a report.
    code!(
        "fn width(a: integer) -> integer { a }\nfn width(a: text) -> text { a }\nfn test() { _ = width(3); _ = width(\"x\"); }"
    );
}

#[test]
fn index_on_a_programs_iterator_is_refused() {
    // @F32 — `x#index` is the position to give to `v[i]`; a type's own `next()` yields values
    // without one.  The loop's `#index` companion exists for every loop, so reading it compiled
    // to an unset slot and the code generator panicked (*"Incorrect var x#index"*).
    code!(
        "struct Ct { at: integer }\noperator next(self: Ct) -> integer? { if self.at > 2 { return null; } self.at += 1; self.at }\nfn test() { c = Ct { at: 0 }; #bound 3 for x in c { assert(x#index > 0, \"i\"); } }"
    )
    .error("'x#index' is the position to use with v[i], and this loop walks values without positions (a generator, or a type's next()); use 'x#count' to number them at index_on_a_programs_iterator_is_refused:3:69");
}

#[test]
fn index_on_a_generator_is_refused() {
    // The same question for a generator, whose loop panicked the code generator the same way —
    // COROUTINE.md claimed `#index` worked there.
    code!(
        "fn gen() -> iterator<integer> { for i in 0..2 { yield i; } }\nfn test() { #bound 2 for x in gen() { assert(x#index > 0, \"i\"); } }"
    )
    .error("'x#index' is the position to use with v[i], and this loop walks values without positions (a generator, or a type's next()); use 'x#count' to number them at index_on_a_generator_is_refused:2:55");
}

#[test]
fn index_on_an_index_collection_is_refused_once() {
    // An `index<T>` loop's `#index` holds an internal record number, and the refusal said so —
    // then left the expression without a value, so `p#index > 0` added a second error about
    // `OpLtInt`'s missing argument.  One refusal, one diagnostic.
    code!(
        "struct Pt { k: integer }\nfn test() { ix: index<Pt[k]> = [Pt { k: 2 }]; for p in ix { assert(p#index > 0, \"i\"); } }"
    )
    .error("#index is not supported on index<T> collections (it holds an internal record number, not a sequential counter); use #count instead at index_on_an_index_collection_is_refused_once:2:77");
}

#[test]
fn exhausted_on_a_type_that_declares_none_is_refused() {
    // `exhausted` answers for a generator only.  The stdlib's `exhausted(gen: reference)`
    // accepted any struct and answered `true` — a value that is no generator was reported as
    // one that finished.
    code!("struct Rs { n: integer }\nfn test() { r = Rs { n: 1 }; assert(exhausted(r), \"e\"); }")
        .error(
            "Unknown function exhausted at exhausted_on_a_type_that_declares_none_is_refused:2:37",
        );
}

#[test]
fn stub_suppresses_missing_variant_warning() {
    // Rect has an empty-body stub — neither missing-variant nor unused-self warns;
    // empty-body-return nudges towards an explicit `{ 0.0 }`.
    code!(
        "enum Shape {\n    Circle { r: float },\n    Rect { w: float, h: float }\n}\nfn area(self: Circle) -> float { self.r * self.r }\nfn area(self: Rect) -> float { }\nfn test() { _ = 1 + 1; }"
    )
    .warning(
        "empty body on `area` implicitly returns the default `float` at stub_suppresses_missing_variant_warning:6:23",
    );
}

// Direct call to stub (empty-body variant method) must not panic
#[test]
fn direct_call_to_stub() {
    // Calling r.area() where area is a stub for Rect must compile without panic.
    code!(
        "enum Shape { Circle { r: float }, Rect { w: float, h: float } }
fn area(self: Circle) -> float { self.r * self.r }
fn area(self: Rect) -> float { }
fn test() { r = Rect { w: 3.0, h: 4.0 }; _ = r.area(); }"
    )
    .warning(
        "empty body on `area` implicitly returns the default `float` at direct_call_to_stub:3:23",
    );
}

// P257 (2026-05-12) — capturing a vector into a closure body used to
// crash both backends with no clean diagnostic: interp panicked with
// "Write to locked store at rec=N fld=M" (src/store.rs:963), native
// rejected with rustc E0308 + E0605 in the generated code, then (2026-05-12)
// rejected at parse.  @PLN93 (#511) implemented the deferred "option (b)":
// a collection is now captured by shared DbRef, so reading / index lookup
// through the capture works.  (`items[idx]` is a nullable vector read → `?? 0`.)
#[test]
fn p257_vector_capture_in_closure_works() {
    code!(
        "fn test() {
    items = [10, 20, 30];
    f = fn(idx: integer) -> integer { items[idx] ?? 0 };
    print(\"{f(1)}\\n\");
}"
    );
}

// @PLN93 (#511) Phase 6b — appending to a captured collection (`h += K{…}` inside a
// closure) is no longer rejected at parse: it lowers to an `OpNewRecord`/`OpFinishRecord`
// insert into the captured DbRef.  This locks in "parses clean" at the unit level; the
// both-backend runtime + leak proof lives in tests/scripts/505-collection-capture.loft.
#[test]
fn p511_bare_append_through_capture_parses() {
    code!(
        "struct K { id: integer, v: integer }
fn c0(cb: fn() -> integer) -> integer { cb() }
fn test() {
    h: hash<K[id]> = [];
    _ = c0(fn() -> integer { h += K { id: 1, v: 42 }; 0 });
    print(\"{len(h)}\\n\");
}"
    );
}

// P257 — the workaround the diagnostic recommends actually works:
// bind the element you need before the lambda, capture the bound
// value (a primitive or Reference) instead of the collection itself.
#[test]
fn p257_bind_before_lambda_workaround_works() {
    code!(
        "fn test() {
    items = [10, 20, 30];
    x = items[1];
    f = fn(dx: integer) -> integer { x + dx };
    print(\"{f(5)}\\n\");
}"
    );
}

// P213 — capturing closure stored in struct field used to panic at
// `src/store.rs:963` ("Write to locked store") in interp and emit
#[test]
fn p213_noncapturing_closure_in_struct_field_works() {
    // Non-capturing closures still parse and work — only the
    // capturing case is rejected.
    code!(
        "struct Box { cb: fn(integer) -> integer }
fn test() {
    b = Box { cb: fn(x: integer) -> integer { x + 1 } };
    print(\"{b.cb(10)}\\n\");
}"
    );
}

// Direct call to a method that exists on the enum but has no implementation for the variant
#[test]
fn direct_call_unimplemented_variant() {
    // r.area() where Rect has no area method at all must give an error, not a panic.
    code!(
        "enum Shape { Circle { r: float }, Rect { w: float, h: float } }
fn area(self: Circle) -> float { self.r * self.r }
fn test() { r = Rect { w: 3.0, h: 4.0 }; r.area(); }"
    )
    .error(
        "`Rect` has no method `area` — it is declared for Circle only.  Give `Rect` its own \
         `fn area(self: Rect)`, or declare a fallback `fn area(self: Shape)` for the variants \
         without one at direct_call_unimplemented_variant:3:49",
    );
}

// --- parallel_for: extra context-argument count validation ---

#[test]
fn parallel_for_missing_context_arg() {
    // Worker expects 1 extra context arg (m) but none is provided.
    code!(
        "struct Item { v: integer } \
         fn scale(r: const Item, m: integer) -> integer { r.v * m } \
         fn test() { items = [Item{v:1}]; parallel_for(scale, items, 1); }"
    )
    .error("parallel_for: wrong number of extra arguments: worker expects 1, got 0 at parallel_for_missing_context_arg:1:150");
}

#[test]
fn parallel_for_unexpected_context_arg() {
    // Worker expects 0 extra args but 1 is provided.
    code!(
        "struct Item { v: integer } \
         fn id(r: const Item) -> integer { r.v } \
         fn test() { items = [Item{v:1}]; mult = 3; parallel_for(id, items, 1, mult); }"
    )
    .error("parallel_for: wrong number of extra arguments: worker expects 0, got 1 at parallel_for_unexpected_context_arg:1:144");
}

#[test]
fn parallel_for_too_many_context_args() {
    // Worker expects 1 extra arg but 2 are provided.
    code!(
        "struct Item { v: integer } \
         fn scale(r: const Item, m: integer) -> integer { r.v * m } \
         fn test() { items = [Item{v:1}]; a = 2; b = 3; parallel_for(scale, items, 1, a, b); }"
    )
    .error("parallel_for: wrong number of extra arguments: worker expects 1, got 2 at parallel_for_too_many_context_args:1:170");
}

// --- For-loop mutation guards ---

#[test]
fn add_to_iterated_vector() {
    // `v += elem` where v is currently being iterated is unsound: get_vector re-reads
    // the length each step, so new elements are visited — risking an infinite loop.
    code!("fn test() { v = [1, 2, 3]; for e in v { v += [4]; } }")
        .warning("Variable e is never read at add_to_iterated_vector:1:40")
        .error("Cannot add elements to 'v' while it is being iterated — use a separate collection or add after the loop at add_to_iterated_vector:1:47");
}

#[test]
fn remove_from_iterated_vector_is_allowed() {
    // `e#remove` adjusts the iterator position after removal — it is the designed,
    // safe way to remove the current element during iteration.  No error expected.
    code!("fn test() { v = [1, 2, 3]; for e in v if e > 1 { e#remove; } }");
}

#[test]
fn add_to_outer_loop_iterated() {
    // The guard catches mutations of a collection iterated by an *outer* loop too.
    code!(
        "fn test() { v = [1, 2, 3]; for e in v { for n in 1..3 { v += [n]; } } }"
    )
    .warning("Variable e is never read at add_to_outer_loop_iterated:1:40")
    .error("Cannot add elements to 'v' while it is being iterated — use a separate collection or add after the loop at add_to_outer_loop_iterated:1:63");
}

#[test]
fn remove_by_key_from_iterated_hash_is_allowed() {
    // loft#1710 makes the walk skip a record removed ahead of it.
    code!(
        "struct H { k: integer } fn test() { h: hash<H[k]> = []; for e in h { h[e.k + 1] = null; } }"
    );
}

#[test]
fn add_to_another_hash_while_iterating_is_allowed() {
    code!(
        "struct H { k: integer } fn test() { h: hash<H[k]> = []; g: hash<H[k]> = []; for e in h { g += [H { k: e.k }]; } }"
    );
}

// T1-10: unused loop variable warning
#[test]
fn unused_loop_var_range() {
    // Loop variable never read in body — should warn.
    code!("fn test() { total = 0; for i in 0..3 { total += 1; } assert(total == 3, \"t\"); }")
        .warning("Variable i is never read at unused_loop_var_range:1:39");
}

#[test]
fn unused_loop_var_int_vector() {
    // Integer-element vector loop — should warn when element never read.
    code!(
        "fn test() {
  items = [1, 2, 3];
  total = 0;
  for item in items { total += 1; }
  assert(total == 3, \"t\");
}"
    )
    .warning("Variable item is never read at unused_loop_var_int_vector:4:22");
}

#[test]
fn unused_loop_var_suppressed_by_underscore() {
    // _ prefix suppresses the warning — consistent with other unused-variable rules.
    code!(
        "fn test() {
  items = [1, 2, 3];
  total = 0;
  for _item in items { total += 1; }
  assert(total == 3, \"t\");
}"
    );
}

#[test]
fn unused_loop_var_used_is_silent() {
    // No warning when the loop variable is actually read.
    code!(
        "fn test() {
  items = [1, 2, 3];
  total = 0;
  for item in items { total += item; }
  assert(total == 6, \"t\");
}"
    );
}

/// Unreachable code after return.
#[test]
fn unreachable_after_return() {
    code!(
        "fn compute() -> integer { return 1; x = 2; x }
fn test() { assert(compute() == 1, \"ok\"); }"
    )
    .warning("Unreachable code after return at unreachable_after_return:1:37");
}

/// Unreachable code after break.
#[test]
fn unreachable_after_break() {
    code!(
        "fn test() {
    for i in 1..5 {
        break;
        assert(false, \"unreachable\");
    };
}"
    )
    .warning("Variable i is never read at unreachable_after_break:2:20")
    .warning("Unreachable code after break at unreachable_after_break:4:9");
}

/// Unreachable code after continue.
#[test]
fn unreachable_after_continue() {
    code!(
        "fn test() {
    for i in 1..5 {
        continue;
        assert(false, \"unreachable\");
    };
}"
    )
    .warning("Variable i is never read at unreachable_after_continue:2:20")
    .warning("Unreachable code after continue at unreachable_after_continue:4:9");
}

/// No warning: return inside an if branch does not terminate the block.
#[test]
fn no_unreachable_after_branch_return() {
    code!(
        "fn compute(x: integer) -> integer {
    if x > 0 { return x };
    0
}
fn test() { assert(compute(5) == 5, \"ok\"); }"
    );
}

/// @PLN48 S2: `spatial<T[x, y]>` is now a working keyed collection (the radix
/// tree), so the old "planned for 1.1+" gate is gone.  What remains is the
/// arity check: a spatial index needs its coordinate key fields, so a bare
/// `spatial<T>` (no key-spec) is a helpful error rather than a silent empty key.
#[test]
fn spatial_needs_coordinate_keys() {
    code!("struct Point { x: integer, y: integer }\nfn test() { xs: spatial<Point> = []; }")
        .error("spatial<T[x, y]> needs coordinate key fields, e.g. spatial<Mob[x, y]> at spatial_needs_coordinate_keys:2:33");
}

/// @PLN48: the Morton code interleaves at most `radix_db::MAX_AXES` (3) axes; a wider
/// `spatial<T[a,b,c,d]>` key would index past the fixed `[u64; MAX_AXES]` code array
/// at runtime (a production panic).  The parser rejects it with a clean diagnostic.
#[test]
fn spatial_rejects_more_than_three_axes() {
    code!("struct P4 { a: integer, b: integer, c: integer, d: integer }\nfn test() { xs: spatial<P4[a, b, c, d]> = []; }")
        .error("spatial<T[…]> supports at most 3 coordinate axes, got 4 at spatial_rejects_more_than_three_axes:2:42");
}

/// loft#799: a `spatial` keyed on TEXT compiled, counted right, and then answered
/// NULL for a key just inserted — indistinguishable from "not found" at the call
/// site.  Refused at declaration now, naming the kind that does key on bytes.
#[test]
fn spatial_rejects_a_text_key() {
    code!("struct Word { w: text, n: integer }\nfn test() { ws: spatial<Word[w]> = []; }")
        .error("a spatial index interleaves its axes into a Morton code, which needs numbers, and `w` is text — use `trie<Word[w]>`, which keys on text and answers a prefix at spatial_rejects_a_text_key:2:35")
        .warning("Variable ws is never read at spatial_rejects_a_text_key:2:16");
}

/// loft#799, the mirror: a `trie` walks one key's BYTES, so a numeric key is the
/// same mistake the other way round.
#[test]
fn trie_rejects_a_numeric_key() {
    code!("struct Pt { x: integer, y: integer }\nfn test() { ps: trie<Pt[x]> = []; }")
        .error("a trie keys on the BYTES of a text field, and `x` is integer — use `spatial<…>` for coordinates, or `sorted<…>` / `index<…>` to order on a number at trie_rejects_a_numeric_key:2:30")
        .warning("Variable ps is never read at trie_rejects_a_numeric_key:2:16");
}

/// A trie orders ONE key's bytes, so several keys have no order to share.
#[test]
fn trie_rejects_two_keys() {
    code!("struct Word { w: text, s: text }\nfn test() { ws: trie<Word[w, s]> = []; }")
        .error("trie<T[k]> keys on exactly ONE text field, got 2 — a trie orders one key's bytes, so several keys have no order to share; use `sorted<T[a, b]>` for a multi-field order at trie_rejects_two_keys:2:35");
}

/// A bare `trie<T>` has no key to walk, so it is a helpful error rather than a
/// silent empty key — the same shape `spatial<T>` gets.
#[test]
fn trie_needs_its_key_field() {
    code!("struct Word { w: text }\nfn test() { ws: trie<Word> = []; }").error(
        "trie<T[k]> needs its text key field, e.g. trie<Word[w]> at trie_needs_its_key_field:2:29",
    );
}

/// F57: write_file on a struct with a collection-type field must produce a compile error.
#[test]
fn write_file_collection_field() {
    code!(
        "struct Item { x: integer }\n\
         struct Record { items: sorted<Item[x]> }\n\
         fn test() {\n\
           f = file(\"out.bin\");\n\
           f#format = LittleEndian;\n\
           r = Record{};\n\
           f += r;\n\
         }"
    )
    .error("write_file: 'Record' has variable-width field 'items' (text/vector/collection) that binary I/O cannot round-trip; serialise a plain fixed-width struct at write_file_collection_field:7:8");
}

/// F57: read_file with `as T` where T has a collection-type field must produce a compile error.
#[test]
fn read_file_collection_field() {
    code!(
        "struct Item { x: integer }\n\
         struct Record { items: sorted<Item[x]> }\n\
         fn test() {\n\
           f = file(\"out.bin\");\n\
           f#format = LittleEndian;\n\
           _ = f#read(8) as Record;\n\
         }"
    )
    .error("read_file: 'Record' has variable-width field 'items' (text/vector/collection) that binary I/O cannot round-trip; serialise a plain fixed-width struct at read_file_collection_field:6:25");
}

/// T1-22: function with `not null` return type that may fall through warns.
/// This genuinely exercises the `not null` feature (the fall-through warning only
/// exists for a not-null return), so — unlike the incidental uses swept out in the
/// arc-E test-hygiene pass — it KEEPS `not null` and asserts BOTH warnings it emits.
#[test]
fn missing_return_not_null() {
    code!(
        "fn classify(n: integer) -> text not null {
    if n > 0 { return \"pos\" };
}
fn test() { _ = classify(1); }"
    )
    .advice(
        "`not null` is deprecated and has no effect — a type is non-null by default now at missing_return_not_null:1:43",
    )
    .warning(
        "Not all code paths return a value — function 'classify' may return null at missing_return_not_null:3:2",
    );
}

/// T1-22: if/else where both branches return — no error, no warning.
/// (This currently produces a false-positive "void should be integer" error.)
#[test]
fn all_paths_return_if_else() {
    code!(
        "fn classify(n: integer) -> integer {
    if n > 0 { return 1 } else { return -1 }
}
fn test() { assert(classify(5) == 1, \"ok\"); }"
    );
}

/// T1-22: if/else both return with `not null` — no warning.
#[test]
fn all_paths_return_not_null() {
    code!(
        "fn classify(n: integer) -> integer {
    if n > 0 { return 1 } else { return -1 }
}
fn test() { assert(classify(5) == 1, \"ok\"); }"
    );
}

/// T1-22: function with `not null` return ending in a direct return — no warning.
#[test]
fn direct_return_not_null() {
    code!(
        "fn always() -> integer {
    return 42
}
fn test() { assert(always() == 42, \"ok\"); }"
    );
}

/// T1-22: last expression in block is non-void — counts as definitely-returns, no warning.
#[test]
fn implicit_return_not_null() {
    code!(
        "fn double(n: integer) -> integer {
    n * 2
}
fn test() { assert(double(3) == 6, \"ok\"); }"
    );
}

#[test]
fn shadow_different_type() {
    // A for-loop variable landing on a plain local is rejected whatever the two types
    // are — loft#915 folded the differing-type case into the one shadow diagnostic, since
    // a loop no longer inherits any binding and the type comparison had nothing left to
    // decide.  Reported on PASS 1, at the loop.
    code!(
        "fn test() {
    x = 1.5;
    v = [1, 2, 3];
    for x in v { }
}"
    )
    .error(
        "loop variable 'x' shadows a local named 'x' — rename the loop \
         variable (e.g. loop_x) or drop the outer `x` if it was a dead \
         placeholder; a loop variable cannot reuse the name of a local still in scope at \
         shadow_different_type:4:17",
    );
}

#[test]
fn shadow_same_type_ok() {
    // C61.local: same-type shadow of an outer local is now rejected at
    // parse time — renaming the loop variable or dropping the outer
    // local are the two documented fixes.  Previously this test was
    // named "_ok" because the reuse silently succeeded; it now pins the
    // rejection to prevent regression.
    code!(
        "fn test() {
    x = 10;
    v = [1, 2, 3];
    for x in v { }
    println(\"{x}\");
}"
    )
    .error(
        "loop variable 'x' shadows a local named 'x' — rename the loop \
         variable (e.g. loop_x) or drop the outer `x` if it was a dead \
         placeholder; a loop variable cannot reuse the name of a local still in scope at \
         shadow_same_type_ok:4:17",
    );
}

#[test]
fn if_expr_without_else() {
    // Using if as a value expression without else is a compile error.
    code!(
        "fn test() {
    x = if true { 42 };
    println(\"{x}\");
}"
    )
    .error("If-expression produces a value but has no else clause; add an else branch or make the body a statement at if_expr_without_else:2:24");
}

#[test]
fn if_expr_with_else_ok() {
    // If-expression with else is fine.
    code!(
        "fn test() {
    x = if true { 42 } else { 0 };
    assert(x == 42, \"ok\");
}"
    );
}

#[test]
fn if_statement_without_else_ok() {
    // If-statement (void body) without else is fine — no error.
    code!(
        "fn test() {
    x = 10;
    if x > 5 {
        println(\"{x}\");
    }
}"
    );
}

#[test]
fn type_cycle_self() {
    // `@FR-T-Recursive` — a struct recursing through a NON-NULL field has no finite value.
    code!("struct Node { val: integer, next: Node }\nfn test() { }")
        .error("`Node.next: Node` makes every Node contain another Node — make it `Node?` at type_cycle_self:1:14");
}

#[test]
fn type_cycle_indirect() {
    // Both fields non-null: every A holds a B that holds an A.
    code!(
        "struct A { val: integer, b: B }
struct B { val: integer, a: A }
fn test() { }"
    )
    .error("`A.b: B` makes every A contain another A — make it `B?` at type_cycle_indirect:1:11")
    .error("`B.a: A` makes every B contain another B — make it `A?` at type_cycle_indirect:2:11");
}

// ── A recursive field is laid out OUT OF LINE (`@FR-L-OutOfLine`, @C159) ──────────────
//
// `Data::field_is_out_of_line` reads the same inline edges `Data::inline_field_defs` names:
// a field whose type reaches its host again holds a child record's number instead of the
// value's bytes.  Every shape below used to be refused as a type of infinite size; each now
// builds and reads back.  A cycle through a TUPLE member has no field to hold the number and
// keeps the refusal, whatever the `?`.

#[test]
fn a_self_nullable_field_is_a_child() {
    code!(
        "struct Node { val: integer, next: Node? }
fn test() {
    n = Node { val: 1, next: Node { val: 2 } };
    assert(n.next.val == 2 && !n.next.next, \"a list of two\");
}"
    );
}

#[test]
fn mutually_nullable_fields_are_children() {
    code!(
        "struct A { val: integer, b: B? }
struct B { val: integer, a: A? }
fn test() {
    x = A { val: 1, b: B { val: 2, a: A { val: 3 } } };
    assert(x.b.a.val == 3 && !x.b.a.b, \"three levels\");
}"
    );
}

#[test]
fn one_nullable_hop_makes_the_cycle_finite() {
    // `(T-Recursive)` asks for a path through non-null struct fields ALONE: `B.a` may be null,
    // so an A ends after one B, and `A.b` needs no `?`.
    code!(
        "struct A { val: integer, b: B }
struct B { val: integer, a: A? }
fn test() {
    x = A { val: 1, b: B { val: 2 } };
    assert(x.b.val == 2 && !x.b.a, \"an A holds a B\");
}"
    );
}

#[test]
fn type_cycle_through_a_tuple_member() {
    // A tuple is its members' bytes (`formal/tuples.md` T-Absent), so a member embeds just as
    // a field does, and has no field to hold a child's number.
    code!("struct Node { val: integer, p: (integer, Node) }\nfn test() { }")
        .error("Struct 'Node' contains itself (directly or indirectly) — use reference<Node> to break the cycle at type_cycle_through_a_tuple_member:1:14");
}

#[test]
fn type_cycle_through_an_optional_tuple_member() {
    code!("struct Node { val: integer, p: (integer, Node?) }\nfn test() { }")
        .error("Struct 'Node' contains itself (directly or indirectly) — use reference<Node> to break the cycle at type_cycle_through_an_optional_tuple_member:1:14");
}

#[test]
fn an_enum_variant_payload_may_hold_its_enum() {
    // An enum's other variants end its recursion, so a variant's field needs no `?`.
    code!(
        "enum CycE { Leaf, Branch { n: CycE } }
fn depth(e: CycE) -> integer {
    match e {
        Leaf => 0,
        Branch { n } => 1 + depth(n),
    }
}
fn test() {
    e = Branch { n: Branch { n: Leaf } };
    assert(depth(e) == 2, \"two branches\");
}"
    );
}

#[test]
fn an_optional_enum_variant_payload_may_hold_its_enum() {
    code!(
        "enum CycE { Leaf, Branch { n: CycE? } }
fn test() {
    e = Branch { n: null };
    assert(\"{e}\" == \"Branch {{n:null}}\", \"an absent child renders null\");
}"
    );
}

#[test]
fn a_struct_and_an_enum_holding_each_other() {
    // The mixed route: the struct reaches the enum through a FIELD and the enum reaches the
    // struct through a VARIANT PAYLOAD — both edges are out of line.
    code!(
        "enum CycE { Leaf, Branch { n: CNode } }
struct CNode { val: integer, e: CycE }
fn test() {
    c = CNode { val: 1, e: Branch { n: CNode { val: 2, e: Leaf } } };
    assert(\"{c}\" == \"{{val:1,e:Branch {{n:{{val:2,e:Leaf {{}}}}}}}}\", \"rendered nested: {c}\");
}"
    );
}

// ── …and stops where the bytes stop.  Seven shapes that RETURN to their own type and are
// finite anyway, so widening the walk must leave every one of them compiling.  The enum pair
// is the load-bearing half: following an enum field is what could start reporting a cycle for
// every program that puts an ordinary enum in a struct.

#[test]
fn a_nullable_reference_self_field_is_not_a_cycle() {
    // The cure the diagnostic names, in the spelling a list's terminator needs: `@FR-L-Null`
    // gives absence the pointer's own `nullref` bytes, so the `?` does not make it inline.
    code!(
        "struct RefNode { val: integer, next: reference<RefNode>? }
fn test() {
    a = RefNode { val: 1, next: null };
    b = RefNode { val: 2, next: a };
    assert(b.next.val == 1 && a.next == null, \"nullable reference<Self> is a linked list\");
}"
    );
}

#[test]
fn a_self_vector_field_is_not_a_cycle() {
    // A collection is a handle into a store of its own, so a tree is finite however deep it
    // returns to itself — and this is the idiomatic spelling for one.
    code!(
        "struct Tree { val: integer, kids: vector<Tree> }
fn test() {
    t = Tree { val: 1, kids: [] };
    assert(len(t.kids) == 0, \"self vector field\");
}"
    );
}

#[test]
fn a_nullable_self_vector_element_is_not_a_cycle() {
    code!(
        "struct Tree { val: integer, kids: vector<Tree?> }
fn test() {
    t = Tree { val: 1, kids: [] };
    assert(len(t.kids) == 0, \"nullable self vector element\");
}"
    );
}

#[test]
fn a_reference_self_tuple_member_is_refused_not_a_cycle() {
    // `@FR-H-RefElem` — a tuple holds no `reference<T>` member (loft#2926); the refusal is the
    // one diagnostic, so the widened cycle walk reports nothing beside it.
    code!(
        "struct Node { val: integer, p: (integer, reference<Node>) }
fn test() { }"
    )
    .error("a tuple cannot hold a `reference<…>` member — a tuple member holds a value; name the pair as a struct with a reference field instead: `struct Link { k: integer, r: reference<T>? }` at a_reference_self_tuple_member_is_refused_not_a_cycle:1:51");
}

#[test]
fn a_value_enum_field_is_not_a_cycle() {
    // The commonest struct field there is.  Following an enum edge must find no payload here.
    code!(
        "enum Colour { Red, Green }
struct Pixel { val: integer, c: Colour }
fn test() {
    p = Pixel { val: 1, c: Red };
    assert(p.val == 1, \"value enum field\");
}"
    );
}

#[test]
fn an_acyclic_struct_enum_field_is_not_a_cycle() {
    // A variant WITH a payload, that simply does not return to the host.
    code!(
        "enum CycE { Leaf, Branch { n: integer } }
struct CNode { val: integer, e: CycE }
fn test() {
    n = CNode { val: 1, e: Leaf };
    assert(n.val == 1, \"acyclic struct-enum field\");
}"
    );
}

#[test]
fn a_reference_self_enum_variant_payload_is_not_a_cycle() {
    // The cure the enum diagnostic names has to work in the enum's own position.
    code!(
        "enum CycE { Leaf, Branch { n: reference<CycE> } }
fn test() { }"
    );
}

#[test]
fn non_cyclic_nested_struct_ok() {
    // Non-cyclic struct nesting is fine.
    code!(
        "struct Inner { x: integer }
struct Outer { i: Inner, y: integer }
fn test() {
    o = Outer { i: Inner { x: 1 }, y: 2 };
    assert(o.i.x == 1, \"nested\");
}"
    );
}

// The four words the language reserves say so, ONCE: the definition then parses under a name no
// call can spell, so the second "Syntax error: unexpected 'sizeof'" these used to pin is gone.
// The message does not describe today's meaning, which the language may extend.

#[test]
fn keyword_sizeof_as_fn() {
    code!("fn sizeof() {}\nfn test() {}")
        .error("`sizeof` is reserved: the language gives it a meaning of its own, now and in later versions, so a program cannot define a function by that name; choose another name at keyword_sizeof_as_fn:1:10");
}

// A10: `fields` is no longer a keyword — it can be used as a function name.

#[test]
fn keyword_debug_assert_as_fn() {
    code!("fn debug_assert() {}\nfn test() {}")
        .error("`debug_assert` is reserved: the language gives it a meaning of its own, now and in later versions, so a program cannot define a function by that name; choose another name at keyword_debug_assert_as_fn:1:16");
}

#[test]
fn keyword_assert_as_fn() {
    code!("fn assert() {}\nfn test() {}")
        .error("`assert` is reserved: the language gives it a meaning of its own, now and in later versions, so a program cannot define a function by that name; choose another name at keyword_assert_as_fn:1:10");
}

#[test]
fn keyword_panic_as_fn() {
    code!("fn panic() {}\nfn test() {}")
        .error("`panic` is reserved: the language gives it a meaning of its own, now and in later versions, so a program cannot define a function by that name; choose another name at keyword_panic_as_fn:1:9");
}

/// P5.3: operator on generic type T produces a generic-specific error.
#[test]
fn generic_operator_error() {
    code!("fn bad<T>(x: T, y: T) -> T { x + y }\nfn test() {}").error(
        "generic type T: operator '+' needs the bound `Addable`; add it to the bounds of T at generic_operator_error:1:36",
    );
}

/// P5.3: field access on generic type T produces a generic-specific error.
#[test]
fn generic_field_error() {
    code!("fn bad<T>(x: T) -> integer { x.name }\nfn test() {}")
        .error("generic type T: field access requires a concrete type at generic_field_error:1:38");
}

// ── A5.1 — Closure capture analysis ─────────────────────────────────────────

/// A5.1: lambda referencing an outer variable is detected as a capture.
#[test]
fn capture_detected() {
    code!("fn test() {\n  count = 0;\n  f = fn(x: integer) { count += x; };\n  f(1);\n}");
}

/// A5.1: lambda that does NOT reference outer variables has no capture error.
#[test]
fn no_capture_no_error() {
    code!("fn test() {\n  f = fn(x: integer) -> integer { x + 1 };\n  assert(f(1) == 2);\n}");
}

/// A5.1: variable defined inside the lambda is not flagged as captured.
#[test]
fn local_not_captured() {
    code!(
        "fn test() {\n  f = fn(x: integer) -> integer { y = x + 1; y };\n  assert(f(1) == 2);\n}"
    );
}

// ── A5.2 — Closure record layout ────────────────────────────────────────────

/// A5.2: closure record is synthesized with the correct captured variable.
#[test]
fn closure_record_single_capture() {
    code!("fn test() {\n  count = 0;\n  f = fn(x: integer) { count += x; };\n  f(1);\n}");
}

/// A5.2: multiple captures produce a record with multiple fields.
#[test]
fn closure_record_multi_capture() {
    // A5.3: multi-capture — captured reads redirect to closure record fields.
    // No more "Unknown variable" errors thanks to the pre-has_var redirect.
    code!(
        "fn test() {\n  a = 1;\n  b = 2.0;\n  f = fn(x: integer) -> float { (a + x) as float + b };\n  assert(f(3) == 6.0);\n}"
    );
}

// ── CO1.5c — e#remove rejection on generator iterators ──────────────────────

#[test]
fn generator_remove_rejected() {
    code!(
        "fn gen() -> iterator<integer> { yield 1; yield 2; }
         fn test() { #bound 2 for n in gen() { n#remove; } }"
    )
    .error("`n#remove` removes from the collection the cursor walks, and `iterator<integer>` keeps no `#remove` — make it by `as` over a mutable collection, or declare a parameter `iterator<…[#remove]>` at generator_remove_rejected:2:57");
}

/// `@FR-L-CapOwn` — a yielded lambda takes a copy of a heap value it captures, and that copy
/// READS the generator's local: no "Variable v is never read".  The yield copy cleared the
/// capture mark that silences the lint and counted no read of its own, so the one variable
/// the lambdas depend on was reported unread, and deleting it as advised breaks the program.
/// `code!` asserts the exact diagnostics: any warning fails this test.
#[test]
fn a_yielded_lambdas_capture_is_read() {
    code!(
        "fn gen() -> iterator<fn() -> integer> {
           v = [1, 2];
           for i in 0..2 { yield fn() -> integer { v[i]! }; }
         }
         fn test() { t = 0; #ends \"two\" for f in gen() { t += f(); } assert(t == 3, \"sum\"); }"
    );
}

// ── Fix #91 — Circular init detection ────────────────────────────────────────

// ── S23 — reject generator functions as par() workers ────────────────────────

/// S23: a worker function whose return type is iterator<T> must be rejected at
/// compile time.  Worker threads run inside par() and cannot advance coroutines
/// from the main thread — calling coroutine_next on an out-of-range index panics.
#[test]
fn par_worker_returns_generator() {
    code!(
        "fn gen_worker(x: integer) -> iterator<integer> { yield x; }
         fn test() {
             items = [1, 2, 3];
             for a in items par(b = gen_worker(a), 1) { assert(b > 0); }
         }"
    )
    .error("parallel worker 'gen_worker' returns iterator<integer> — generator functions cannot be used as parallel workers at par_worker_returns_generator:4:51");
}

/// loft#998 — `x#break` naming a declared NON-loop local was an internal compiler error.
///
/// `Variables::loop_nr` walked the enclosing-loop chain and exited on its CONDITION, so
/// falling off the end returned the chain length — one past the deepest valid level, with
/// no "not found" signal. `Scopes::scan` then indexed `loops.len() - lv - 1` and
/// underflowed a `usize`: *"internal compiler error … index is 18446744073709551615"*,
/// which names neither the mistake nor a cure. Both backends.
///
/// It now answers `Option`, because "not found" and "the outermost loop" are different
/// answers and one number cannot carry both, and the parser reports — which is where the
/// source position and the author's spelling are.
///
/// The message names what CAN be written, and the enclosing loops' variables are the whole
/// answer to that: innermost first, so a nested pair reads `j#break` before `i#break`.
#[test]
fn a_non_loop_variable_in_break_says_so() {
    code!("fn test() { k = 0; for j in 1..=3 { if j == 2 { k#break } } }").error(
        "`k` is not a loop variable — `k#break` names the loop to break by the variable that loop binds, and no enclosing loop binds `k`; write a plain `break` for the innermost loop, or `j#break` at a_non_loop_variable_in_break_says_so:1:58",
    );
}

/// The `continue` twin, in a `while` — which binds NO variable, so the only cure to offer
/// is the plain form. A cell that only ever saw `for` would not have found that.
#[test]
fn a_non_loop_variable_in_continue_says_so() {
    code!("fn test() { k = 0; #ends \"k < 3 stops holding\" while k < 3 { k#continue } }").error(
        "`k` is not a loop variable — `k#continue` names the loop to continue by the variable that loop binds, and no enclosing loop binds `k`; write a plain `continue` at a_non_loop_variable_in_continue_says_so:1:74",
    );
}

/// Nested loops list both, innermost first — the order the author reads them in.
#[test]
fn the_cure_lists_the_enclosing_loops_innermost_first() {
    code!("fn test() { z = 1; for i in 1..=2 { for j in 1..=2 { z#break } } }").error(
        "`z` is not a loop variable — `z#break` names the loop to break by the variable that loop binds, and no enclosing loop binds `z`; write a plain `break` for the innermost loop, or `j#break` or `i#break` at the_cure_lists_the_enclosing_loops_innermost_first:1:63",
    )
    .warning("Variable i is never read at the_cure_lists_the_enclosing_loops_innermost_first:1:36")
    .warning("Variable j is never read at the_cure_lists_the_enclosing_loops_innermost_first:1:53");
}

/// OUTSIDE a loop the break refusal is the right one, and stays the ONLY one — adding "…and
/// `k` is not a loop variable" says the same thing twice from further away.  It names why a
/// function handed a loop's cursor cannot end that loop, and the two cures (`@FR-I-Cursor`).
#[test]
fn outside_a_loop_keeps_its_own_message() {
    code!("fn test() { k = 0; k#break }")
        .error("Cannot break outside a loop: `k#break` leaves a loop of this function, and a function cannot end its caller's loop — answer a value the loop tests (`if !step(c) { break; }`), or take the rest of the cursor at outside_a_loop_keeps_its_own_message:1:29");
}

/// loft#996, C132 — a SLICE on a program's type is ONE refusal, never `Expect token ]` at the
/// `..`: the refusal reads the rest of the bracket so the caller's `]` still matches.  A
/// method `at` beside it is an ordinary method and changes nothing.
#[test]
fn opindex_slice_says_what_to_write() {
    code!(
        "struct Ring996 { data: vector<integer> }
fn at(self: Ring996, i: integer) -> integer { return self.data[i] ?? 0; }
fn test() { r = Ring996 { data: [7, 8, 9] }; _x = r[0..2]; }"
    )
    .error(
        "`Ring996` cannot be indexed: `[…]` belongs to the built-in collections — give \
         `Ring996` a method that reads an element, and call it at \
         opindex_slice_says_what_to_write:3:56",
    );
}

/// The other caller of the same "unresolved worker" sentinel: a worker name that does
/// not exist. Both refusals answer `(u32::MAX, Unknown)` from `parse_parallel_worker`,
/// and `build_parallel_for_ir` has to read that ONE sentinel two opposite ways — on
/// pass 1 it means "not resolved yet" (a worker declared below the loop, loft#988, where
/// typing `b` as `integer` pins the slot and pass 2 can no longer refine it), on pass 2
/// it means "will never resolve, and the error is already reported", where `b` needs a
/// usable type or every use of it in the body earns a second diagnostic under the first.
///
/// The pass is what tells them apart. This cell holds the pass-2 half for the second
/// caller: exactly one error, with `b > 0` in the body silent (the `code!` harness fails
/// on any diagnostic not asserted here).
#[test]
fn par_worker_that_does_not_exist_reports_once() {
    code!(
        "fn test() {
             items = [1, 2, 3];
             for a in items par(b = no_such_worker(a), 1) { assert(b > 0); }
         }"
    )
    .error("Unknown function 'no_such_worker' at par_worker_that_does_not_exist_reports_once:3:55");
}

// ── T1.11 — Tuple type constraints ───────────────────────────────────────────

// T1.11a (Plan-06 phase 4d): the original rejection of tuple-typed struct
// fields ("tuples are stack-only values that cannot be heap-allocated")
// has been LIFTED.  Tuple fields now lay out their elements inline using
// the synthetic `__tuple<…>` struct's positions, mirroring how index
// bookkeeping triples are placed atomically.  See
// `parser/mod.rs::set_field_check`/`get_val` (Type::Tuple arms) and the
// `/tmp/tup_field*.loft` smoke tests for the working behaviour.

/// T1.11b: compound assignment on a tuple LHS must produce a clear diagnostic
/// instead of a generic internal error.
#[test]
fn tuple_compound_assign_rejected() {
    code!("fn test() { a = 1; b = 2; (a, b) += (1, 2); }")
        .error("compound assignment is not supported for tuple destructuring — use (a, b) = expr instead at tuple_compound_assign_rejected:1:36");
}

/// P206: a `match` arm written with `->` (the lambda return-arrow) instead
/// of the canonical `=>` separator must produce a clear diagnostic — and
/// MUST NOT hang the parser.  Before the fix, `lexer.token("=>")` failed
/// silently, the lexer never advanced, and the surrounding arm-loop spun
/// indefinitely consuming gigabytes of memory before OOM-kill.
#[test]
fn p206_match_arrow_rejected_scalar() {
    code!("fn test() { x = 1; match x { 0 => 0, _ -> 99 } }")
        .error("match arm separator is `=>`, not `->` at p206_match_arrow_rejected_scalar:1:42");
}

/// P206: same hazard inside a tuple match — the `parse_tuple_match` loop
/// shares the arrow-consume helper and must report the same diagnostic.
#[test]
fn p206_match_arrow_rejected_tuple() {
    code!("fn test() { t = (1, 2); match t { (0, _) => 0, (a, b) -> a + b } }")
        .error("match arm separator is `=>`, not `->` at p206_match_arrow_rejected_tuple:1:57");
}

/// plan-18/01: an or-pattern containing `@`-bindings (`x @ 1 | x @ 2 => …`)
/// previously hung the parser indefinitely.  `parse_match_pattern`
/// doesn't recognise `name @ pattern` inside the or-pattern loop — it
/// only handles literals, ranges, and bare expressions — so the
/// inner parse stopped without consuming `@`, and the outer
/// scalar/tuple/enum match loop re-entered pattern parsing on the
/// same unconsumed token (infinite loop, eventually OOM).
///
/// Fix: `expect_match_arm_arrow` now recovers via
/// `lexer.recover_to(&[",", "}", ";"])` after a missing `=>` so the
/// outer loop can pick up the next arm or exit cleanly.  The
/// diagnostic stays "Expect token =>".
#[test]
fn plan18_at_binding_in_or_pattern_does_not_hang() {
    code!("fn test() { n = 2; match n { x @ 1 | x @ 2 => 0, _ => 99 } }")
        .error("Expect token => at plan18_at_binding_in_or_pattern_does_not_hang:1:41");
}

// ── I1/I3 — Interface declarations ───────────────────────────────────────────

/// I3: a minimal empty interface declaration parses without error.
#[test]
fn interface_empty_parses() {
    code!("interface Foo {}\nfn test() {}");
}

/// I3: an interface with method signatures parses without error.
#[test]
fn interface_with_method_parses() {
    code!("interface Showable { fn display(self: Self) -> text }\nfn test() {}");
}

/// I3: a duplicate interface name is rejected with a "Redefined interface" diagnostic.
#[test]
fn interface_duplicate_name_rejected() {
    code!("interface Foo {}\ninterface Foo {}\nfn test() {}")
        .error("Cannot redefine interface 'Foo' at interface_duplicate_name_rejected:2:16");
}

// ── I3.1 — op-sugar in interface bodies ──────────────────────────────────────

/// C132, Q13 (@PLN182): an interface names the definition that meets it, so the symbol
/// spelling `op >=` is refused, naming the `operator` member to write.
#[test]
fn interface_op_sugar_is_refused_naming_the_operator_member() {
    code!("interface Rankable { op >= (self: Self, other: Self) -> boolean }\nfn test() {}")
        .error("an interface names the definition that meets it: `op >=` is spelled `operator compare(self: Self, other: Self) -> Ordering` at interface_op_sugar_is_refused_naming_the_operator_member:1:29");
}

/// …and a reserved operator (`&`, `^`) has no `operator` form a type can define yet.
#[test]
fn interface_op_sugar_for_a_reserved_operator_is_refused() {
    code!(
        "interface Combinable { op & (self: Self, other: Self) -> Self\n\
                                op ^ (self: Self, other: Self) -> Self }\nfn test() {}"
    )
    .error("an interface names the definition that meets it: `op &` is spelled a method a type can define; this operator is reserved at interface_op_sugar_for_a_reserved_operator_is_refused:1:30")
    .error("an interface names the definition that meets it: `op ^` is spelled a method a type can define; this operator is reserved at interface_op_sugar_for_a_reserved_operator_is_refused:2:7");
}

// ── I4 — <T: Bound> bound syntax ─────────────────────────────────────────────

/// I4: `fn foo<T: Ordered>(x: T) -> T` with a valid interface bound parses
/// without error and stores the bound for later satisfaction checking.
#[test]
fn generic_fn_with_bound_parses() {
    code!("fn identity<T: Ordered>(x: T) -> T { x }\nfn test() {}");
}

/// I4: a bound name that does not exist must produce a clear diagnostic.
#[test]
fn generic_fn_unknown_bound_errors() {
    code!("fn foo<T: NonExistent>(x: T) -> T { x }\nfn test() {}")
        .error("'NonExistent' is not a known interface at generic_fn_unknown_bound_errors:1:32");
}

/// I4: a struct name used as a type bound must be rejected — only interfaces are valid bounds.
#[test]
fn generic_fn_struct_as_bound_errors() {
    code!("struct Point { x: integer }\nfn foo<T: Point>(x: T) -> T { x }\nfn test() {}")
        .error("'Point' is not an interface — bounds must be interface names at generic_fn_struct_as_bound_errors:2:26");
}

// ── I5 — Factory-method restriction ──────────────────────────────────────────

/// I5: a method that returns `Self` without a leading `self: Self` parameter
/// is a factory method and must be rejected in phase 1.
#[test]
fn interface_factory_method_rejected() {
    code!("interface Creatable { fn create() -> Self }\nfn test() {}")
        .error("'create' returns Self without a 'self: Self' first parameter, and that parameter is what names the type Self stands for — take the starting value as a parameter instead (`fn f<T: I>(…, start: T) -> T`) at interface_factory_method_rejected:1:44");
}

// ── I6/I10 — Satisfaction checking diagnostics ───────────────────────────────

/// I6/I10: calling a bounded generic function with a type that does NOT implement
/// the required interface method must produce a clear "does not satisfy" diagnostic.
#[test]
fn satisfaction_check_fails_missing_method() {
    code!(
        "struct Thing { x: integer }
         fn pick_first<T: Ordered>(a: T, _b: T) -> T { a }
         fn test() { _ = pick_first(Thing{x:1}, Thing{x:2}) }"
    )
    .error("'Thing' does not satisfy interface 'Ordered': missing `operator compare(self: Thing, other: Thing) -> Ordering` at satisfaction_check_fails_missing_method:3:61");
}

/// @PLN125 A2a: an implementor whose method returns a DIFFERENT named type than
/// the interface declares does not satisfy it, and the message names both.
///
/// Before this, satisfaction checked only that a method of the right NAME
/// existed. What saved most programs was not a check but a coincidence: the
/// generic body is typed from the INTERFACE's return, so a field the interface's
/// type lacks fails later as `Unknown field Rows.m` — a message about the wrong
/// type, at the use site, blaming the caller. Give both structs the same field
/// name and even that went quiet while the call returned from the concrete
/// record.
#[test]
fn satisfaction_check_fails_on_a_different_return_type() {
    code!(
        "struct Rows { n: integer }
         struct ConnRows { pad: text, n: integer }
         interface Db { fn sel(self: Self) -> Rows }
         struct Conn { k: integer }
         fn sel(self: Conn) -> ConnRows { ConnRows { pad: \"p\", n: self.k } }
         fn go<D: Db>(d: D) -> integer { r = d.sel(); r.n }
         fn test() { _ = go(Conn{k:1}) }"
    )
    .error(
        "'Conn' does not satisfy interface 'Db': 'sel' returns 'ConnRows' but the \
         interface declares 'Rows' at satisfaction_check_fails_on_a_different_return_type:7:40",
    );
}

/// @PLN125 A2a, the other side: `Self` in the interface's return substitutes to
/// the concrete type, so an implementor returning ITSELF satisfies `-> Self`.
/// A check that compared the two types literally would reject every such
/// interface, which is most of them.
#[test]
fn satisfaction_accepts_self_as_the_return_type() {
    code!(
        "interface Maker { fn mk(self: Self) -> Self }
         struct A { v: integer }
         fn mk(self: A) -> A { A { v: self.v + 1 } }
         fn bump<M: Maker>(m: M) -> M { m.mk() }
         fn test() { assert(bump(A{v:1}).v == 2, \"-> Self resolves per implementor\"); }"
    );
}

/// @PLN125 A2c: the bound on an associated type is a promise about the COMPANION,
/// and the only place it can be kept is the monomorph — the companion is per
/// implementor, so `type Rows: Cursor` cannot be checked until one is chosen.
///
/// The message names all four parties because three of them are invisible at the
/// call site: the reader wrote `use_it(s)` and is being told about a type they
/// never mentioned, so it has to say how that type was reached.
#[test]
fn associated_type_companion_must_satisfy_its_bound() {
    code!(
        "interface Cursor { fn width(self: Self) -> integer }
         interface Source { type Rows: Cursor
                            fn open(self: Self) -> Self.Rows }
         struct Bad { z: integer }
         struct S1 { t: text }
         fn open(self: S1) -> Bad { Bad { z: len(self.t) } }
         fn use_it<S: Source>(s: S) -> integer { r = s.open(); r.width() }
         fn test() { _ = use_it(S1{t:\"x\"}) }"
    )
    .error(
        "'S1' binds 'Source.Rows' to 'Bad', which does not satisfy the declared bound \
         'Cursor': missing width at associated_type_companion_must_satisfy_its_bound:8:44",
    );
}

/// @PLN125 A2c: an implementor's methods must AGREE about what the companion is.
///
/// The companion is inferred from every position where the interface named the
/// placeholder — the return of `open`, the parameter of `feed`. An implementor
/// that answers two different types there does not have one companion, and
/// binding to whichever the walk reached first would make the monomorph depend on
/// declaration order rather than on what the author wrote.
#[test]
fn associated_type_companion_must_be_one_type() {
    code!(
        "interface Cursor { fn width(self: Self) -> integer }
         interface Source { type Rows: Cursor
                            fn open(self: Self) -> Self.Rows
                            fn feed(self: Self, r: Self.Rows) -> integer }
         struct RowsA { a: integer }
         struct RowsB { b: integer }
         fn width(self: RowsA) -> integer { self.a }
         fn width(self: RowsB) -> integer { self.b }
         struct S2 { t: text }
         fn open(self: S2) -> RowsA { RowsA { a: len(self.t) } }
         fn feed(self: S2, r: RowsB) -> integer { r.b + len(self.t) }
         fn use_it<S: Source>(s: S) -> integer { r = s.open(); r.width() }
         fn test() { _ = use_it(S2{t:\"x\"}) }"
    )
    .error(
        "'S2' does not agree with itself about 'Source.Rows': 'open' and 'feed' name \
         different types for it at associated_type_companion_must_be_one_type:13:44",
    );
}

/// @PLN125 A2c: an associated type's name is a TYPE name and follows the same
/// rule as every other one.
///
/// It is also load-bearing rather than cosmetic: it becomes the
/// `t_<LEN><Interface>.<Name>_<method>` dispatch stub, whose LEN prefix is parsed
/// back to recover the method name — an underscore in it would split that name in
/// the wrong place and silently leave the call on the template stub.
#[test]
fn associated_type_name_must_be_camel_case() {
    code!(
        "interface Cursor { fn width(self: Self) -> integer }
         interface Source { type row_set: Cursor
                            fn open(self: Self) -> Self.row_set }
         fn test() {}"
    )
    .error(
        "Associated type 'row_set' must be CamelCase at \
         associated_type_name_must_be_camel_case:2:42",
    );
}

/// C132 (@PLN182 Q10): `[…]` belongs to the built-in collections, and a program's type is
/// refused naming the cure — a method that reads an element.
#[test]
fn indexing_a_type_without_op_index_names_the_method() {
    code!(
        "struct Plain { v: integer }
         fn test() { p = Plain { v: 1 }; p[0] }"
    )
    .error(
        "`Plain` cannot be indexed: `[…]` belongs to the built-in collections — give `Plain` \
         a method that reads an element, and call it at \
         indexing_a_type_without_op_index_names_the_method:2:45",
    );
}

/// C132 (@PLN182 Q10): a type variable is subscripted no more than a program's type is —
/// `[…]` belongs to the built-in collections, and the cure is a bound with a reading method.
#[test]
fn indexing_an_unbounded_type_variable_is_refused() {
    code!(
        "fn bad<I>(x: I) -> integer { x[0] }
         fn test() { bad([7]) }"
    )
    .error(
        "generic type I: `[\u{2026}]` belongs to the built-in collections — bound `I` by an \
         interface with a method that reads an element, and call it \
         at indexing_an_unbounded_type_variable_is_refused:1:33",
    );
}

/// C132 (@PLN182 Q10): no type defines `[…]`, so an interface requiring it could be met by
/// nothing; it is refused where it is written, naming the member to require instead.
#[test]
fn an_interface_cannot_require_a_subscript() {
    code!(
        "interface Indexable { op [] (self: Self, i: integer) -> integer }
         fn test() { }"
    )
    .error(
        "an interface cannot require `[\u{2026}]`: it belongs to the built-in collections, and \
         no type defines it — require a method that reads an element (`fn at(self: Self, i: \
         integer) -> \u{3c4}`) at an_interface_cannot_require_a_subscript:1:30",
    );
}

/// C132: `x[i] = …` on a program's type is the one subscript refusal, and the place is not
/// the receiver — `b[0] = 9` is never read as `b = 9`, which retyped `b`.
#[test]
fn assigning_through_op_index_is_refused() {
    code!(
        "struct Bits { words: vector<integer> }
         fn at(self: Bits, i: integer) -> integer { self.words[i] ?? 0 }
         fn test() { b = Bits { words: [1,2] }; b[0] = 9; }"
    )
    .error(
        "`Bits` cannot be indexed: `[…]` belongs to the built-in collections — give `Bits` a \
         method that reads an element, and call it at assigning_through_op_index_is_refused:3:52",
    );
}

/// @PLN125 arc B: `operator drop` cannot return.
///
/// It runs at a closing brace with no caller left to tell, and loft has no
/// runtime errors (C80), so a result would go nowhere. That is a real semantic
/// weakening and it is the design: anything whose failure MATTERS stays an
/// explicit call — `tx.commit()` answers, the scope end does not. Saying so at
/// the declaration beats letting an author write a `-> boolean` nobody reads.
#[test]
fn op_drop_cannot_return() {
    code!(
        "struct Tx { t: text }
         operator drop(self: Tx) -> boolean { self.t != \"\" }
         fn test() { x = Tx { t: \"a\" }; }"
    )
    .error(
        "`operator drop` cannot return — it runs at scope end with no caller to answer; \
         anything whose failure matters stays an explicit call at op_drop_cannot_return:2:36",
    );
}

/// @PLN125 arc B: `operator drop` takes only the receiver — the compiler calls it, so a
/// second argument has nowhere to come from.
///
/// The POSITION is part of the promise. Both checks run after the whole body is
/// parsed, so the lexer cursor has already reached the next declaration — these
/// used to assert `3:12`, which is `fn test`, a function neither message names.
#[test]
fn op_drop_takes_only_self() {
    code!(
        "struct Tx { t: text }
         operator drop(self: Tx, extra: integer) { assert(extra > 0, self.t) }
         fn test() { x = Tx { t: \"a\" }; }"
    )
    .error(
        "`operator drop` takes only `self` — the compiler calls it, so a second argument has \
         nowhere to come from at op_drop_takes_only_self:2:51",
    );
}

/// `(H-Copy-Lease)`: `operator copy` runs on the new structure a copy makes, called by the compiler
/// like `operator drop`, so it answers nothing and takes nothing but `self`.
#[test]
fn op_copy_takes_only_self_and_cannot_return() {
    code!(
        "struct Tx { t: text }
         operator drop(self: Tx) { assert(self.t != \"\", \"t\") }
         operator copy(self: Tx, extra: integer) -> boolean { extra > 0 && self.t != \"\" }
         fn test() { x = Tx { t: \"a\" }; }"
    )
    .error(
        "`operator copy` cannot return — it runs on the new copy with no caller to answer; \
         anything whose failure matters stays an explicit call \
         at op_copy_takes_only_self_and_cannot_return:3:52",
    )
    .error(
        "`operator copy` takes only `self` — the compiler calls it, so a second argument has \
         nowhere to come from at op_copy_takes_only_self_and_cannot_return:3:52",
    );
}

/// `@FR-F-Render` — a rendering that REACHES a tuple is refused, not only a bare one.
///
/// Asked of the formatted type alone, `"{v}"` over a vector of tuples took the record walker
/// and printed the synthetic `__tuple`'s member names — `[{_0:1,_1:"a"}]`, an internal
/// spelling the language does not have.  `:j` keeps the object the JSON chapter documents
/// (`tests/docs/24-json.loft` pins it), so these pins are the PLAIN form.
#[test]
fn formatting_a_vector_of_tuples_is_refused() {
    code!("fn test() { v = [(1, \"a\")]; print(\"{v}\"); }").error(
        "Cannot format type vector<(integer, text)> \u{2014} it reaches the tuple \
         (integer, text), and a tuple has no rendering; format the members you want (`.0`, \
         `.1`) or give that tuple a named struct at formatting_a_vector_of_tuples_is_refused:1:40",
    );
}

/// The same one level in: a struct whose FIELD is a tuple.
#[test]
fn formatting_a_struct_with_a_tuple_field_is_refused() {
    code!(
        "struct Holder { t: (integer, text) }
fn test() { h = Holder { t: (1, \"a\") }; print(\"{h}\"); }"
    )
    .error(
        "Cannot format type Holder \u{2014} it reaches the tuple (integer, text), and a tuple \
         has no rendering; format the members you want (`.0`, `.1`) or give that tuple a \
         named struct at formatting_a_struct_with_a_tuple_field_is_refused:2:52",
    );
}

/// loft#845: `"{v}"` on an UNBOUNDED type variable is refused, and the message
/// names the bound that renders it.
///
/// A format string picks its op from the value's TYPE, and in a template the only
/// type available is the parameter's — an attribute-less struct, so a reference.
/// Substitution replaces types, not the ops chosen from them, so the monomorph
/// ran the RECORD formatter against a concrete value. Measured over every
/// argument kind, not one produced a right answer: `integer` / `float` /
/// `boolean` / `character` / an enum SIGSEGV'd on `--interpret` and were `E0308`
/// on `--native`; `text` and a struct rendered the literal `{}` on both. So this
/// refuses nothing that worked.
///
/// It is also the rule the rest of the language already applies — inside a
/// generic only the BOUNDS may be relied on, as a method call, a subscript
/// (@PLN125 arc C) and an operator all say. `Printable` is that bound, and the
/// bounded path renders correctly on both backends for every kind
/// (`tests/scripts/845-generic-format.loft`).
/// loft#1147 — and this test is LOAD-BEARING beyond its own subject.  Type-variable bounds
/// are keyed by NAME, so every generic in the program spelling its variable `T` shares one
/// `T` definition and one bounded generic anywhere mints the bound's stubs for all of them.
/// Adding an `Equatable + Printable` generic to the stdlib turned this refusal into an
/// ACCEPT, with nothing in the user's file changed — the format site was asking whether the
/// stub existed rather than whether this function's bounds declare it, which is the question
/// `call_op` already asks.  If this test ever goes green-by-accepting again, that leak is
/// back.
#[test]
fn formatting_an_unbounded_type_variable_is_refused() {
    code!(
        "fn show<T>(v: T) -> text { \"{v}\" }
         fn test() { assert(show(7) == \"7\", \"never reached\") }"
    )
    .error(
        "generic type T cannot be formatted — `\"{\u{2026}}\"` needs a bound that renders \
         it; write `<T: Printable>` (every built-in satisfies it, and a user type does by \
         defining `operator to_text(self: T) -> text`) at \
         formatting_an_unbounded_type_variable_is_refused:1:33",
    );
}

/// loft#1147 — the same leak, swept across every surface a bound can reach.  An UNBOUNDED
/// `<T>` must be refused each of these however many bounded generics the stdlib carries: a
/// stub minted for `min_of<T: Ordered>`, `sum<T: Addable>`, `tree_walk<T: Walkable>` or
/// `assert_eq<T: Equatable + Printable>` is that function's licence, not everyone's.
#[test]
fn an_unbounded_type_variable_reaches_no_bound_s_method() {
    code!("fn bad<T>(a: T, b: T) -> boolean { a == b }\nfn test() {}")
        .error("generic type T: operator '==' needs the bound `Equatable`; add it to the bounds of T at an_unbounded_type_variable_reaches_no_bound_s_method:1:43");
    code!("fn bad<T>(a: T, b: T) -> boolean { a != b }\nfn test() {}")
        .error("generic type T: operator '!=' needs the bound `Equatable`; add it to the bounds of T at an_unbounded_type_variable_reaches_no_bound_s_method:1:43");
    code!("fn bad<T>(a: T, b: T) -> boolean { a < b }\nfn test() {}")
        .error("generic type T: operator '<' needs the bound `Ordered`; add it to the bounds of T at an_unbounded_type_variable_reaches_no_bound_s_method:1:42");
    // loft#1151 — the SWAPPED spellings name the operator the author WROTE.  `handle_operator`
    // resolves `a > b` as `b < a` and `a >= b` as `b <= a`, and the refusal used to report the
    // rewritten one: a program that typed `>=` was told about `<=`.
    code!("fn bad<T>(a: T, b: T) -> boolean { a > b }\nfn test() {}")
        .error("generic type T: operator '>' needs the bound `Ordered`; add it to the bounds of T at an_unbounded_type_variable_reaches_no_bound_s_method:1:42");
    code!("fn bad<T>(a: T, b: T) -> boolean { a >= b }\nfn test() {}")
        .error("generic type T: operator '>=' needs the bound `Ordered`; add it to the bounds of T at an_unbounded_type_variable_reaches_no_bound_s_method:1:43");
    code!("fn bad<T>(a: T, b: T) -> boolean { a <= b }\nfn test() {}")
        .error("generic type T: operator '<=' needs the bound `Ordered`; add it to the bounds of T at an_unbounded_type_variable_reaches_no_bound_s_method:1:43");
    code!("fn bad<T>(v: T) -> text { v.to_text() }\nfn test() {}")
        .error("generic type T: field access requires a concrete type at an_unbounded_type_variable_reaches_no_bound_s_method:1:37");
}

/// The swapped spellings name their operands in the order the author wrote them too: `v >= 0`
/// on a vector reported *"on 'integer' and 'vector<integer>'"*, the order `handle_operator`
/// resolved it in (`0 <= v`).  `<` and `<=` are not swapped; `>` and `>=` are.
#[test]
fn a_swapped_comparison_names_its_operands_in_source_order() {
    code!("fn test() { v = [1]; assert(v >= 0, \"x\"); }")
        .error("No matching operator '>=' on 'vector<integer>' and 'integer' at a_swapped_comparison_names_its_operands_in_source_order:1:35");
    code!("fn test() { v = [1]; assert(v > 0, \"x\"); }")
        .error("No matching operator '>' on 'vector<integer>' and 'integer' at a_swapped_comparison_names_its_operands_in_source_order:1:34");
    code!("fn test() { v = [1]; assert(0 > v, \"x\"); }")
        .error("No matching operator '>' on 'integer' and 'vector<integer>' at a_swapped_comparison_names_its_operands_in_source_order:1:34");
    code!("fn test() { v = [1]; assert(v <= 0, \"x\"); }")
        .error("No matching operator '<=' on 'vector<integer>' and 'integer' at a_swapped_comparison_names_its_operands_in_source_order:1:35");
}

/// loft#1147 — and the leak does not need the stdlib at all: a user's OWN bounded generic
/// mints the stub, and the unbounded one BESIDE IT in the same file used to borrow it.
/// Measured on the pre-fix build, this program compiled and printed `1 2`; `bad` reached
/// `good`'s `Printable` through nothing but the shared spelling of `T`.
#[test]
fn a_bounded_generic_does_not_lend_its_bound_to_an_unbounded_sibling() {
    code!(
        "fn good<T: Printable>(v: T) -> text { \"{v}\" }\n\
         fn bad<T>(v: T) -> text { \"{v}\" }\n\
         fn test() {}"
    )
    .error(
        "generic type T cannot be formatted \u{2014} `\"{\u{2026}}\"` needs a bound that renders \
            it; write `<T: Printable>` (every built-in satisfies it, and a user type does by \
            defining `operator to_text(self: T) -> text`) at \
            a_bounded_generic_does_not_lend_its_bound_to_an_unbounded_sibling:2:32",
    );
}

// ── fix-tvscope — Type variable namespace ────────────────────────────────────

// fix-tvscope's `struct T` pin is GONE, and its subject moved to
// `issues::a_struct_named_like_a_stdlib_type_variable_compiles`.  It asserted that a struct
// named after a stdlib type variable is refused — which a FILE never did (the reader's source
// and the stdlib's are two namespaces) and only this harness, the REPL and a `<host>` string
// saw, because all three parse at the stdlib's own source id on purpose.  @PLN165 E5–E7 made
// `U` such a variable too and the asymmetry stopped being invisible: seven `struct U` tests
// broke.  The placeholder now gives its flat name up to a declaration from another file, so
// every path agrees, and the diagnostic is left for a same-FILE clash.

// ── Fix #91 — Circular init detection ────────────────────────────────────────

/// #91: two init fields referencing each other via $ should produce an error.
#[test]
fn circular_init_error() {
    code!("struct Bad {\n  a: integer init($.b),\n  b: integer init($.a),\n}\nfn test() {}")
        .error("circular init dependency: a -> b -> a at circular_init_error:2:3")
        .error("circular init dependency: b -> a -> b at circular_init_error:3:3");
}

// ── C42 — Unknown variable diagnostic ───────────────────────────────────────

/// C42: using an undefined variable name produces a clear error.
#[test]
fn unknown_variable_error() {
    code!("fn test() -> integer { reuslt = 42; result }")
        .error("Unknown variable 'result' — did you mean 'reuslt'? at unknown_variable_error:1:37")
        .warning("Variable reuslt is never read at unknown_variable_error:1:32");
}

// ── P128: File-scope constants accept type annotations (FIXED) ─────────────
//
// `parse_constant` (src/parser/definitions.rs:392) now consumes an optional
// `: type` annotation between the identifier and `=`. The annotation is
// parsed (so the parser accepts the form) but the literal's inferred type
// is the source of truth — a future enhancement could validate the two
// match after dep-list normalisation.
//
// Regression guard: the form must keep parsing without errors.
#[test]
fn p128_constant_with_type_annotation_parses() {
    code!("QUAD: vector<integer> = [1, 2, 3];\nfn test() {}");
    // No .error() calls — parses cleanly.
}

// ── P85b: User type/enum/struct shadowing a stdlib constant ─────────────────
//
// Defining a user type whose name collides with a stdlib constant (e.g.
// `enum E { ... }` collides with `pub E = OpMathEFloat()`) used to produce
// a compiler PANIC like `Cannot change returned type on [164]E to float
// twice was E`.  Both `enum` and `struct` now emit a clear, actionable
// diagnostic naming the conflicting definition's location.
#[test]
fn p85b_enum_shadowing_stdlib_constant_emits_diagnostic() {
    let s = loft::platform::sep_str();
    code!("enum E { Foo, Bar }\nfn test() {}").error(&format!(
        "enum 'E' conflicts with a constant of the same name already defined \
         at default{s}01_code.loft:377:24 — pick a different name \
         at p85b_enum_shadowing_stdlib_constant_emits_diagnostic:1:9"
    ));
}

#[test]
fn p85b_struct_shadowing_stdlib_constant_emits_diagnostic() {
    let s = loft::platform::sep_str();
    code!("struct E { n: integer }\nfn test() {}").error(&format!(
        "struct 'E' conflicts with a constant of the same name already defined \
         at default{s}01_code.loft:377:24 — pick a different name \
         at p85b_struct_shadowing_stdlib_constant_emits_diagnostic:1:11"
    ));
}

#[test]
fn p85b_type_shadowing_stdlib_constant_emits_diagnostic() {
    let s = loft::platform::sep_str();
    code!("type E = integer;\nfn test() {}").error(&format!(
        "type 'E' conflicts with a constant of the same name already defined \
         at default{s}01_code.loft:377:24 — pick a different name \
         at p85b_type_shadowing_stdlib_constant_emits_diagnostic:1:9"
    ));
}

#[test]
fn p85b_constant_shadowing_stdlib_constant_emits_diagnostic() {
    let s = loft::platform::sep_str();
    code!("E = 42;\nfn test() {}").error(&format!(
        "constant 'E' conflicts with a constant of the same name already defined \
         at default{s}01_code.loft:377:24 — pick a different name \
         at p85b_constant_shadowing_stdlib_constant_emits_diagnostic:1:8"
    ));
}

// A second `struct` of a taken name reports the conflict ONCE: its fields used to be parsed
// into the first definition, so every shared field name also read "already declared".
#[test]
fn struct_defined_twice_reports_only_the_conflict() {
    code!(
        "struct Range { lo: integer, hi: integer }\n\
         struct Range { lo: integer, hi: integer, step: integer }\n\
         fn test() {}"
    )
    .error(
        "struct 'Range' conflicts with a struct of the same name already defined \
         at struct_defined_twice_reports_only_the_conflict:1:15 — pick a different name \
         at struct_defined_twice_reports_only_the_conflict:2:15",
    );
}

// The kind is named with its article: "an enum", not "a enum".
#[test]
fn enum_defined_twice_names_the_kind_with_its_article() {
    code!("enum Shape { A, B }\nenum Shape { A, C }\nfn test() {}").error(
        "enum 'Shape' conflicts with an enum of the same name already defined \
         at enum_defined_twice_names_the_kind_with_its_article:1:13 — pick a different name \
         at enum_defined_twice_names_the_kind_with_its_article:2:13",
    );
}

// ── P85c: file-scope-only declarations rejected with a clean diagnostic ─────
//
// Putting `struct`, `enum`, `type`, `interface`, `use`, `pub`, or a named
// `fn name(...)` inside a function body used to produce a cascade of
// confusing errors (`Expect token =`, `Expect constants to be in upper case`,
// `Syntax error: unexpected ...`).  parse_block now detects these keywords
// at the statement boundary and emits a single clear diagnostic.  Lambdas
// (`fn(args) { ... }`) are still allowed because they parse as expressions.
#[test]
fn p85c_struct_inside_fn_emits_diagnostic() {
    code!("fn test() {\n  struct Inner { v: integer }\n  x = 5;\n}").error(
        "'struct' definitions must be at file scope, not inside a function or block \
         at p85c_struct_inside_fn_emits_diagnostic:2:3",
    );
}

#[test]
fn p85c_enum_inside_fn_emits_diagnostic() {
    code!("fn test() {\n  enum Inner { A, B }\n  x = 5;\n}").error(
        "'enum' definitions must be at file scope, not inside a function or block \
         at p85c_enum_inside_fn_emits_diagnostic:2:3",
    );
}

/// @C63 — a plain nested `fn` is a local (`@FR-L-FnNested`); a generic one stays a definition of
/// the file scope.
#[test]
fn p85c_generic_fn_inside_fn_emits_diagnostic() {
    code!("fn test() {\n  fn inner<T>(x: T) -> T { x }\n  x = 5;\n}").error(
        "'fn' definitions must be at file scope, not inside a function or block \
         at p85c_generic_fn_inside_fn_emits_diagnostic:2:3",
    );
}

/// @C63 — an `operator` is a method of its type and is defined at file scope as a `fn` is; one
/// inside a body is refused by name rather than as a syntax error (`Expect token ;`).
#[test]
fn c63_operator_inside_fn_emits_diagnostic() {
    code!(
        "struct T { x: integer }\nfn test() {\n  operator plus(self: T, o: T) -> T { o }\n  x = 5;\n}"
    )
    .error(
        "'operator' definitions must be at file scope, not inside a function or block \
         at c63_operator_inside_fn_emits_diagnostic:3:3",
    );
}

#[test]
fn c61_nested_same_name_loop_rejected() {
    // C61: nested `for i { for i { } }` silently aliases the outer
    // iterator's `#index` companion, causing wrong runtime results.
    // The parser now rejects it with an actionable rename hint.
    code!(
        "fn test() {\n  \
           for i in 0..3 {\n    \
             for i in 10..13 { }\n  \
           }\n\
         }"
    )
    .error(
        "loop variable 'i' shadows the enclosing loop's 'i' — \
         rename the inner loop variable (e.g. inner_i); loft does \
         not support nested same-name loops at c61_nested_same_name_loop_rejected:3:22",
    )
    .warning("Variable i is never read at c61_nested_same_name_loop_rejected:2:18")
    // The inner loop's `i` is its own binding (`i#1`) and is unread as well.
    .warning("Variable i is never read at c61_nested_same_name_loop_rejected:3:22");
}

#[test]
fn c61_local_shadow_rejected() {
    // C61.local: a for-loop variable that would silently clobber a
    // same-named outer local is rejected at parse time with a rename
    // hint.  Unblocked by PROBLEMS.md #139's OpReserveFrame fix, which
    // made it possible to rename stdlib docs without tripping the
    // slot-allocator TOS mismatch on layout changes.
    code!(
        "fn run() -> integer {\n  \
           x = 99;\n  \
           for x in 0..3 { }\n  \
           x\n\
         }"
    )
    .expr("run()")
    .error(
        "loop variable 'x' shadows a local named 'x' — rename the loop \
         variable (e.g. loop_x) or drop the outer `x` if it was a dead \
         placeholder; a loop variable cannot reuse the name of a local still in scope at \
         c61_local_shadow_rejected:3:18",
    );
}

#[test]
fn c61_local_shadow_renamed_ok() {
    // Regression guard: renaming the loop variable keeps the outer
    // local intact.
    code!(
        "fn run() -> integer {\n  \
           x = 99;\n  \
           for loop_x in 0..3 { _ = x + loop_x; }\n  \
           x\n\
         }"
    )
    .expr("run()")
    .result(Value::Int(99));
}

#[test]
fn c61_local_dropped_outer_ok() {
    // Regression guard: dropping the dead outer placeholder is the
    // other documented fix.  `a` is live only inside the loop.
    code!(
        "fn run() -> integer {\n  \
           t = 0;\n  \
           for a in 1..6 { t += a; }\n  \
           t\n\
         }"
    )
    .expr("run()")
    .result(Value::Int(15));
}

#[test]
fn c61_nested_different_names_ok() {
    // Regression guard: nested loops with *different* names still parse.
    code!(
        "fn run() -> integer {\n  \
           total = 0;\n  \
           for i in 0..3 { for j in 10..13 { total += j + i; } }\n  \
           total\n\
         }"
    )
    .expr("run()")
    .result(Value::Int(108));
}

#[test]
fn c61_sequential_same_name_ok() {
    // Regression guard: sequential same-name loops (non-nested) remain
    // valid — only nested aliasing is rejected.
    code!(
        "fn run() -> integer {\n  \
           a = 0;\n  \
           for i in 0..3 { a += i; }\n  \
           b = 0;\n  \
           for i in 10..13 { b += i; }\n  \
           a + b\n\
         }"
    )
    .expr("run()")
    .result(Value::Int(36));
}

#[test]
fn p85c_lambda_inside_fn_still_works() {
    // Regression guard: lambda expressions (`fn(args) { ... }`) must not
    // trigger the file-scope-only diagnostic.
    code!(
        "fn test() {\n  f = fn(x: integer) -> integer { x * 2 };\n  \
         assert(f(5) == 10, \"lambda\");\n}"
    );
}

// ── L1: error recovery after token failures ─────────────────────────────────
//
// Missing `;` at end of a statement used to produce a cascade of four+
// errors ("Expect token ;", "Expect token }", "Expect constants to be in
// upper case style", "Syntax error: unexpected ..."). The parser now calls
// `Lexer::recover_to(&[";", "}"])` after a failed `token(";")` inside
// `parse_block`, resynchronising to the next statement boundary.
#[test]
fn l1_missing_semicolon_single_diagnostic() {
    // Missing `;` between `x = 1` and `y = 2;`. Should produce exactly one
    // error, not a cascade.
    code!("fn test() {\n  x = 1\n  y = 2;\n  assert(x + y == 3, \"\");\n}")
        .error("Expect token ; at l1_missing_semicolon_single_diagnostic:2:8");
}

#[test]
fn l1_missing_semicolon_in_body_single_diagnostic() {
    code!("fn foo(x: integer) -> integer {\n  y = x + 1\n  y * 2\n}\nfn test() {}")
        .error("Expect token ; at l1_missing_semicolon_in_body_single_diagnostic:2:12");
}

// ── Diagnostic position: the caret belongs to the construct, not to the cursor ──
//
// `Lexer::position` is the scan cursor — the END of the token the parser is HOLDING.
// A check that can only run once a construct is complete (a `const` write, a nullable
// reaching a non-null slot, a capture in a parallel arm) therefore raises with the
// cursor already on the NEXT token, and when that token is on a later line the caret
// lands on a line the construct does not occupy.  Measured before the fix: `a = 42`
// with `}` on its own line reported the const write AT the `}`, and blank lines
// between them carried it further still — the same statement, three different
// answers.  `Lexer::report_pos` attributes such a diagnostic to where the consumed
// source stops instead, so the three layouts below agree.
//
// The assertion is LAYOUT-INDEPENDENCE, not a hand-picked line: all three write the
// offending statement on line 2, so all three must report line 2 — and, since the const
// question became ONE check ahead of the lowering routes rather than one inside each of
// them, the same COLUMN too.  The write is `a = 42`, which ends at column 8, so the caret
// is column 9 whatever terminates the statement.  A hand-guessed
// expectation would only pin the layout it was written for.
#[test]
fn a_diagnostic_names_its_own_line_whatever_follows_it() {
    // A compound write (`+=`): the const refusal reports where the statement's source was
    // consumed, the position these four pin; `=` on a parameter is refused at its name
    // (`@FR-F-ParamNoAssign`).
    // Terminated on its own line — the `;` kept the cursor on line 2 by luck, which
    // is why this cell always passed and the two below did not exist.  It read 2:10 while
    // the per-route checks ran after the `;` had been consumed; asked before the routes,
    // the guard sees the same consumed source as the two unterminated layouts below.
    code!("fn f(a: const integer) {\n  a += 42;\n}\nfn test() { f(1); }")
        .error(
            "Cannot modify const parameter 'a'; remove 'const' or use a local copy \
             at a_diagnostic_names_its_own_line_whatever_follows_it:2:10",
        )
        .warning(
            "Parameter a is never read at a_diagnostic_names_its_own_line_whatever_follows_it:1:25",
        );
}

#[test]
fn a_diagnostic_names_its_own_line_under_a_shebang() {
    // The `#!` first line is skipped by the lexer and must still be COUNTED: before the
    // fix every diagnostic in a bare script named the line above the one the editor shows
    // (@PLN179 finding 007 — measured on the seeder port: a bad format width on line 30
    // reported at 29).
    code!("#!/usr/bin/env loft\nfn f(a: const integer) {\n  a += 42;\n}\nfn test() { f(1); }")
        .error(
            "Cannot modify const parameter 'a'; remove 'const' or use a local copy \
             at a_diagnostic_names_its_own_line_under_a_shebang:3:10",
        )
        .warning(
            "Parameter a is never read at a_diagnostic_names_its_own_line_under_a_shebang:2:25",
        );
}

#[test]
fn a_diagnostic_names_its_own_line_with_no_terminator() {
    code!("fn f(a: const integer) {\n  a += 42\n}\nfn test() { f(1); }")
        .error(
            "Cannot modify const parameter 'a'; remove 'const' or use a local copy \
             at a_diagnostic_names_its_own_line_with_no_terminator:2:10",
        )
        .warning(
            "Parameter a is never read at a_diagnostic_names_its_own_line_with_no_terminator:1:25",
        );
}

#[test]
fn a_diagnostic_names_its_own_line_across_blank_lines() {
    // The distance is unbounded: whatever the parser must skip to find the next token
    // is how far the caret used to drift.
    code!("fn f(a: const integer) {\n  a += 42\n\n\n}\nfn test() { f(1); }")
        .error(
            "Cannot modify const parameter 'a'; remove 'const' or use a local copy \
             at a_diagnostic_names_its_own_line_across_blank_lines:2:10",
        )
        .warning(
            "Parameter a is never read at a_diagnostic_names_its_own_line_across_blank_lines:1:25",
        );
}

// A diagnostic that IS about the token the parser is holding keeps that token's
// position, and says so at the site.  These two are the opt-outs, pinned here so a
// later widening of the consumed-source default cannot take them silently: the
// keyword is still the current token when the refusal is raised, and the first token
// of the unreachable statement is what "unreachable code" is about.
#[test]
fn a_current_token_diagnostic_still_names_the_current_token() {
    code!("fn test() {\n  struct Inner { a: integer }\n}").error(
        "'struct' definitions must be at file scope, not inside a function or block \
             at a_current_token_diagnostic_still_names_the_current_token:2:3",
    );
}

// ── A whole-CONSTRUCT check still names the part it is about ────────────────────
//
// These checks can only run once the construct is complete, so `report_pos`'s
// consumed-source default lands on its closing brace — right, but not useful: a
// struct has many fields and "somewhere in this struct" is not an answer. Each site
// holds a better position and now uses it. `scripts/diag_position_audit.py --brace`
// went 19 → 4 → 0 over the corpus across the two passes.
#[test]
fn each_circular_init_cycle_names_its_own_field() {
    // The axis is field COUNT: the cycle runs a -> b -> c -> a among four fields that
    // are not in it, so a caret that merely picked the first field, or the struct, or
    // its brace would be visible here. Each message names its own head field first,
    // and lands on that field's line.
    code!(
        "struct Many {
  p: integer = 1,
  a: integer = $.b,
  q: integer = 2,
  b: integer = $.c,
  r: integer = 3,
  c: integer = $.a,
}
fn test() { m = Many {}; assert(m.p == 1, \"\"); }"
    )
    .error("circular init dependency: a -> b -> c -> a at each_circular_init_cycle_names_its_own_field:3:3")
    .error("circular init dependency: b -> c -> a -> b at each_circular_init_cycle_names_its_own_field:5:3")
    .error("circular init dependency: c -> a -> b -> c at each_circular_init_cycle_names_its_own_field:7:3");
}

#[test]
fn a_generator_tail_value_names_the_tail() {
    code!(
        "fn gsrc(n: integer) -> iterator<integer> { yield n; }
fn gtail() -> iterator<integer> {
  gsrc(1)
}
fn test() { #ends \"gtail() runs out\" for v in gtail() { assert(v == 1, \"\"); } }"
    )
    .error(
        "a generator's body produces values only through `yield`, so this tail value is \
         discarded — `for v in <generator>() { yield v; }` forwards another generator's \
         values, and a bare statement ends the body \
         at a_generator_tail_value_names_the_tail:3:9",
    );
}

// All four narrowing POSITIONS, in one fixture, because three of them were already
// right and only the return tail was not — a fixture with the broken one alone would
// not show that the fix left the working three alone.
#[test]
fn a_narrowing_names_its_own_line_in_every_position() {
    code!(
        "struct NBox { f: i32 }
fn takes(v: i32) -> integer { 1 }
fn ret_tail(n: integer) -> i32 {
  n
}
fn test() {
  n = 5000000000;
  a: i32 = n;
  b = takes(n);
  c = NBox { f: n };
  d = ret_tail(n);
  assert(a == 0 && b == 0 && c.f == 0 && d == 0, \"\");
}"
    )
    // the return tail — the one that landed on the closing brace
    .error("cannot implicitly narrow integer to i32 (may lose data) — give it a fallback with `?? <value>`, or make the destination `i32?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 2147483647`) at a_narrowing_names_its_own_line_in_every_position:4:3")
    // the three that always worked, pinned so the fix cannot quietly move them
    .error("cannot implicitly narrow integer to i32 (may lose data) — give it a fallback with `?? <value>`, or make the destination `i32?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 2147483647`) at a_narrowing_names_its_own_line_in_every_position:8:14")
    .error("cannot implicitly narrow integer to i32 (may lose data) — give it a fallback with `?? <value>`, or make the destination `i32?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 2147483647`) at a_narrowing_names_its_own_line_in_every_position:9:16")
    .error("cannot implicitly narrow integer to i32 (may lose data) — give it a fallback with `?? <value>`, or make the destination `i32?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 2147483647`) at a_narrowing_names_its_own_line_in_every_position:10:20")
    .warning("Parameter v is never read at a_narrowing_names_its_own_line_in_every_position:2:30");
}

// ── P54 struct-enum blockers (BITING_PLAN § P54) ─────────────────────────
//
// Regression guards for the struct-enum compiler bugs surfaced while
// building JsonValue.  Each bug is tracked as B1..B7 in BITING_PLAN.md.
// Fixed bugs pin the diagnostic-or-success behaviour; open bugs land as
// `#[ignore]`'d with the expected future state so the test goes green
// automatically when the fix lands.

/// B2 was originally: `fn mk() -> Shade { Shade.N }` for a mixed-kind
/// enum (unit + struct-field variants) errored with 'Shade should be
/// Shade on return from block' because the unit variant's declared
/// `Type::Enum(d, false, _)` didn't unify with the struct-enum-upgraded
/// parent's `Type::Enum(d, true, _)`.
///
/// Full fix now lands (`parse_enum_values` post-pass syncs every
/// variant's type to the final parent type), so the compile passes
/// cleanly with no diagnostic.  Runtime use of the returned
/// struct-enum is still blocked by B3/B4 — tracked separately in
/// `tests/issues.rs::p54_b3_single_variant_return`.
#[test]
fn p54_b2_unit_variant_return_compiles() {
    // No .error() or .fatal() — the test passes when compilation
    // produces no diagnostics.
    code!(
        "pub enum Shade { N, V { v: integer } }
fn mk() -> Shade { Shade.N }
fn test() {}"
    );
}

/// `--features emit-repro` writes the assembled test source to
/// `/tmp/loft-repro/<name>.loft` before executing, with a thin
/// `fn main() { test(); }` tail appended so the file is directly
/// runnable via `target/release/loft <path>`.  Test name MUST match
/// the generated filename — `Test::drop` uses `stdext::function_name!()`.
#[cfg(feature = "emit-repro")]
#[test]
fn emit_repro_produces_runnable_loft_file() {
    let path = "/tmp/loft-repro/emit_repro_produces_runnable_loft_file.loft";
    let _ = loft::file_access::remove_file(path);

    code!(
        "fn run() -> integer {
    1 + 2
}"
    )
    .expr("run()")
    .result(Value::Int(3));

    let contents = loft::file_access::read_to_string(path).unwrap_or_else(|e| {
        panic!("emit-repro: expected {path} to be written but read failed: {e}")
    });
    assert!(
        contents.contains("fn run() -> integer {"),
        "emit-repro: body missing from {path}:\n---\n{contents}"
    );
    assert!(
        contents.contains("pub fn test()"),
        "emit-repro: test() wrapper missing from {path}:\n---\n{contents}"
    );
    assert!(
        contents.contains("fn main() {") && contents.contains("test();"),
        "emit-repro: runnable `fn main() {{ test(); }}` tail missing from {path}:\n---\n{contents}"
    );
}

// ── Binary-format lint (Phase 2c post-migration hardening) ────────────
//
// `f += <integer>` without an explicit width cast writes 8 bytes post-2c,
// which silently breaks pre-2c binary writers expecting 4-byte fields.
// The parser warns when it sees a bare integer write to a file variable.
// Explicit width casts (`as i32`, `as u8`, `as integer`, etc.) silence
// the warning.

#[test]
fn binary_write_bare_integer_warns() {
    code!("fn test() {\n  f = file(\"/tmp/lint_a.bin\");\n  f += 42;\n}").warning(
        "`f += <integer>` without a width cast writes 8 bytes, and a binary file \
             (BigEndian / LittleEndian) usually wants an exact width at \
             binary_write_bare_integer_warns:3:11",
    );
}

#[test]
fn binary_write_narrow_cast_silent() {
    // `as i32` gives an explicit 4-byte width → no warning.
    code!("fn test() {\n  f = file(\"/tmp/lint_b.bin\");\n  f += 42 as i32;\n}");
}

#[test]
fn binary_write_integer_cast_silent() {
    // `as integer` documents an intentional 8-byte write → no warning.
    code!("fn test() {\n  f = file(\"/tmp/lint_c.bin\");\n  f += 42 as integer;\n}");
}

/// @P315 — a float literal in a `vector<single>` must be a COMPILE ERROR (no
/// silent float→single truncation; the old behaviour silently promoted the
/// declared element type and wrote 8-byte values into 4-byte slots → heap
/// corruption).  The user writes a `single` literal (`1.0f`) or `as single`.
#[test]
fn p315_float_literal_into_single_vector() {
    // One diagnostic per offending element (clean parse recovery, like the
    // sibling "No common type" path) — both float literals are rejected.
    // loft#1146 — the SUFFIX is named first: it is the cure `LOFT.md`'s own example
    // writes and the one that costs no conversion.  The cast stays for non-literals.
    code!("fn test() { v: vector<single> = [1.0, 2.0]; }")
        .error(
            "cannot store float elements in a vector<single> (would lose precision); \
             write `single` literals with the `f` suffix (`[1.0f, 2.0f]`), or cast each \
             element with 'as single' at \
             p315_float_literal_into_single_vector:1:38",
        )
        .error(
            "cannot store float elements in a vector<single> (would lose precision); \
             write `single` literals with the `f` suffix (`[1.0f, 2.0f]`), or cast each \
             element with 'as single' at \
             p315_float_literal_into_single_vector:1:43",
        );
}

/// A non-numeric element in a declared numeric vector is another type, not a precision loss:
/// the refusal said "would lose precision" and offered `as integer` for a text or a vector.
/// Numeric narrowing keeps that advice, in a literal and in a comprehension body alike.
#[test]
fn a_non_numeric_element_refusal_names_no_precision_loss() {
    code!("fn test() { v: vector<integer> = [\"a\"]; }").error(
        "cannot store text elements in a vector<integer> at \
         a_non_numeric_element_refusal_names_no_precision_loss:1:39",
    );
    code!("fn test() { v: vector<integer> = [for x in 0..2 { \"{x}\" }]; assert(len(v) == 2, \"n\"); }").error(
        "cannot store text elements in a vector<integer> at \
         a_non_numeric_element_refusal_names_no_precision_loss:1:59",
    );
    code!("fn test() { v: vector<integer> = [1.5]; }").error(
        "cannot store float elements in a vector<integer> (would lose precision); cast each \
         element explicitly with 'as integer' at \
         a_non_numeric_element_refusal_names_no_precision_loss:1:39",
    );
}

/// loft#1146 — every refusal a `single` earns names the `f` literal suffix, which
/// `LOFT.md` calls the FIRST cure and states three times.  Before this, all three
/// prescribed `as` and none of them mentioned the suffix, so a reader who did not
/// already know it could not reach it from the message; the scalar one additionally
/// offered "use a new variable name", which is actively wrong here — the name is not
/// the problem and a second variable earns the same rejection.
#[test]
fn single_refusals_name_the_f_suffix() {
    // The scalar store.  "use a new variable name" is GONE, not merely reordered.
    code!("fn test() { x: single = 1.5; }").error(
        "Variable 'x' cannot change type from single to float; a bare decimal literal is \
         `float` — write it with the `f` suffix (`1.5f`), or cast the value with \
         `as single` at single_refusals_name_the_f_suffix:1:29",
    );
}

/// loft#1146 — a suffix that is not `f` used to be lexed as a separate identifier, so
/// `1.5s` reported "Expect token ;" — a missing semicolon, which names nothing the
/// author did.  The run is consumed, so this is ONE diagnostic and not that one plus a
/// parse error behind it.
#[test]
fn a_bad_numeric_suffix_names_the_suffix_set() {
    code!("fn test() { x = 1.5s; }").error(
        "`s` is not a numeric suffix; write `f` for a `single` literal (`1.5f`) or `d` for a \
         `float` (`1.5d`) — a bare decimal literal is a `float`, and a `single` in a `#width 32` \
         file at a_bad_numeric_suffix_names_the_suffix_set:1:21",
    );
}

/// GitHub #256 — SUPERSEDED by @PLN17 (three-state boolean).  A boolean now has a
/// real null sentinel (byte 255), so `??` works: `null ?? x` discharges to `x`, and
/// `false` (which is NOT null) stays `false` — no silent fall-through.  The
/// null-check is `lhs == null` (raw `== 255`), not the value's truthiness.
#[test]
fn gh256_bool_null_coalesce_supported() {
    // `false` is not null, so `false ?? true` keeps `false` (the #256 footgun is gone).
    expr!("false ?? true").result(Value::Boolean(false));
}

/// GitHub #253, `@FR-E-Truthy`, @C69 — `!` on a value whose type has no `?` is refused, a narrow
/// range that has no null and an `integer` alike.
#[test]
fn gh253_bang_on_a_present_value_is_refused() {
    code!("fn test() { h: u8 = 3; n = 4; if !h { h = 4; } if !n { n = 5; } }")
        .error(
            "`!` needs a `boolean`, and this is a value of type `u8`, which becomes one by itself only \
             with a `?` in its type — write the test: `h != 0` at \
             gh253_bang_on_a_present_value_is_refused:1:35",
        )
        .error(
            "`!` needs a `boolean`, and this is a value of type `integer`, which becomes one by itself only \
             with a `?` in its type — write the test: `n != 0`, or `n != null` for a value that is there at \
             gh253_bang_on_a_present_value_is_refused:1:52",
        );
}

/// GitHub #253 companion — `!` on a value declared with a `?` asks whether it is absent.
#[test]
fn gh253_bang_on_nullable_is_quiet() {
    code!("fn test() { n: integer? = 0; r = 3; if !n { r = 4; } assert(r == 3, \"ok\"); }");
}

/// A collection element is a plain fn-ref (DESIGN_DECISIONS.md C116, loft#247): a
/// CAPTURING closure headed into one is refused at compile time, with the struct-field
/// route named.  Covers the detectable shapes — a direct capturing lambda, and a call to
/// a function that RETURNS one (`[make(1)]`, a closure factory).
#[test]
fn gh247_capturing_closure_in_vector_rejected_direct() {
    code!("fn test() { k = 3; fs: vector<fn() -> integer> = [fn() -> integer { k * 2 }]; }")
        .error(
            "a capturing closure cannot be stored in a collection: a collection has one element \
         layout and each capture set is its own record shape — hold it in a struct field, or \
         store a non-capturing fn that reads the state from a struct field \
         at gh247_capturing_closure_in_vector_rejected_direct:1:77",
        )
        .warning(
            "Variable fs is never read at gh247_capturing_closure_in_vector_rejected_direct:1:23",
        );
}

#[test]
fn gh247_capturing_closure_in_vector_rejected_call() {
    code!(
        "fn make(k: integer) -> fn() -> integer { fn() -> integer { k * 2 } }
fn test() { fs: vector<fn() -> integer> = [make(1)]; }"
    )
    .error(
        "a capturing closure cannot be stored in a collection: a collection has one element \
         layout and each capture set is its own record shape — hold it in a struct field, or \
         store a non-capturing fn that reads the state from a struct field \
         at gh247_capturing_closure_in_vector_rejected_call:2:52",
    )
    .warning("Variable fs is never read at gh247_capturing_closure_in_vector_rejected_call:2:16");
}

/// Non-capturing closures and named fn-refs in a vector still work (not rejected).
#[test]
fn gh247_noncapturing_closure_in_vector_ok() {
    code!(
        "fn dbl(x: integer) -> integer { x * 2 }\nfn test() { fs: vector<fn(integer) -> integer> = [dbl, fn(y: integer) -> integer { 7 }]; assert(len(fs) == 2, \"fs\"); }"
    );
}

// ── #302 — expression diagnostics point at the offending token's start ───────
// Before the fix the caret landed on the statement terminator (the `;` / past
// the closing `)`); the lexer's current position at detection time, not the
// offending sub-expression's start.  Each case pins the corrected column.

/// An unknown variable as a call argument points at the variable, not the `;`.
#[test]
fn p302_unknown_var_arg_column() {
    code!("fn test() { print(undefinedvar); }")
        .error("Unknown variable 'undefinedvar' at p302_unknown_var_arg_column:1:19");
}

/// A type-mismatched argument points at the argument's start, not the `;`.
/// @C100 — `print` stays text-only: a non-text argument is refused.
#[test]
fn p302_type_mismatch_arg_column() {
    code!("fn test() { print(1 + 2); }")
        .error("expected text, got integer on argument 1 of call to print — a format string turns a value into text: `\"{…}\"` at p302_type_mismatch_arg_column:1:19");
}

/// An undefined type in a struct literal yields `unknown type '…'` at the type
/// name's start — not a misleading `Expect token ;` mid-`{`.
///
/// @P376 — a genuinely-undefined struct construction (`NoSuchType { … }`) is
/// reported as ONE clean error.  Pass 1 defers the unknown construction (so a
/// real forward / cross-package `Cell { … }` resolves silently in pass 2); when
/// the name is still undefined in pass 2 it is a typo, and the assigned variable
/// is POISONED with `Type::Never` so every downstream read (`print(x)`, field
/// access, the post-parse unknown-type sweep) is silenced — no cascade.
#[test]
fn p302_unknown_type_struct_literal() {
    code!("fn test() { x = NoSuchType { a: 1 }; print(x); }")
        .error("unknown type 'NoSuchType' at p302_unknown_type_struct_literal:1:17");
}

/// @P376 (sibling) — an undefined VARIABLE on an assignment RHS, then used in a
/// format string, used to produce the same 8-error cascade + nested-string
/// fatal as the unknown-struct path.  The assignment poisons the variable to
/// `Never` (pass 2), so only the root "Unknown variable 'qqq'" remains.
#[test]
fn p376_undefined_var_rhs_no_cascade() {
    code!("fn test() { p = qqq; print(\"{p.name}\"); }")
        .error("Unknown variable 'qqq' at p376_undefined_var_rhs_no_cascade:1:17");
}

/// @P376 (sibling) — an undefined FUNCTION call on an assignment RHS.  The
/// failed call leaves its discarded target `Var(p)` as the RHS, so the cascade
/// tail used to be a spurious "Unknown variable 'p'"; the poison + the
/// `code == target` skip leave only the root "Unknown function".
#[test]
fn p376_undefined_fn_rhs_no_cascade() {
    code!("fn test() { p = nofn(1); print(\"{p.name}\"); }")
        .error("Unknown function nofn at p376_undefined_fn_rhs_no_cascade:1:17");
}

/// @P376 (sibling) — a directly interpolated undefined variable.  Returning
/// `Void` from the format expression used to abort mid-placeholder, cascading
/// "Expect token )" + "expected text, got void" + a nested-string fatal; the
/// format expression now poisons to `Never` and parses the `{…}` cleanly.
#[test]
fn p376_undefined_var_in_format_no_cascade() {
    code!("fn test() { print(\"{zzz}\"); }")
        .error("Unknown variable 'zzz' at p376_undefined_var_in_format_no_cascade:1:21");
}

// @PLN87 — `&` is a BIND-SITE link marker ("link this binding instead of copying
// it"), not an assignment target.  `&var = …` / `&o.f = …` is invalid; a linked
// binding is reassigned with a plain `var = …` (no `&`), and a valid RHS link
// (`c = &v[0]`) is unaffected.
#[test]
fn pln87_amp_on_assignment_target_is_error() {
    code!("fn test() { x = 5; print(\"{x}\\n\"); &x = 3; print(\"{x}\\n\"); }")
        .error("`&` cannot appear on the left of an assignment — it marks a binding as a link to its source at the binding site (`x = &src`), not an assignment target; drop the `&` (the binding is already linked) at pln87_amp_on_assignment_target_is_error:1:40");
}

#[test]
fn pln87_amp_on_field_target_is_error() {
    code!("struct O { y: integer } fn test() { o = O { y: 1 }; print(\"{o.y}\\n\"); &o.y = 3; }")
        .error("`&` cannot appear on the left of an assignment — it marks a binding as a link to its source at the binding site (`x = &src`), not an assignment target; drop the `&` (the binding is already linked) at pln87_amp_on_field_target_is_error:1:77");
}

#[test]
fn pln87_amp_on_compound_assign_target_is_error() {
    code!("fn test() { x = 5; print(\"{x}\\n\"); &x += 3; print(\"{x}\\n\"); }")
        .error("`&` cannot appear on the left of an assignment — it marks a binding as a link to its source at the binding site (`x = &src`), not an assignment target; drop the `&` (the binding is already linked) at pln87_amp_on_compound_assign_target_is_error:1:41");
}

// @PLN87 #1 — `&`'s operand must be a PLACE (variable / struct field / vector element),
// never a temporary (literal, computed value, or call result).
#[test]
fn pln87_amp_on_temporary_paren_is_error() {
    code!("fn test() { b = &(1 + 2); print(\"{b}\\n\"); }")
        .error("`&` requires an addressable operand — a variable, struct field, or vector element — not a temporary (a literal, computed value, or call result) at pln87_amp_on_temporary_paren_is_error:1:26");
}

#[test]
fn pln87_amp_on_call_result_is_error() {
    code!("fn mk() -> integer { 5 } fn test() { b = &mk(); print(\"{b}\\n\"); }")
        .error("`&` requires an addressable operand — a variable, struct field, or vector element — not a temporary (a literal, computed value, or call result) at pln87_amp_on_call_result_is_error:1:48");
}

#[test]
fn pln87_amp_on_literal_is_error() {
    code!("fn test() { b = &123; print(\"{b}\\n\"); }")
        .error("`&` requires an addressable operand — a variable, struct field, or vector element — not a temporary (a literal, computed value, or call result) at pln87_amp_on_literal_is_error:1:22");
}

// @PLN87 — `&` is NOT a general operator: valid only as the whole RHS of a binding
// (`a = &b`).  As a call argument or a sub-expression it is an error — a `&` parameter
// is called WITHOUT `&` (the reference comes from the parameter's type).
#[test]
fn pln87_amp_as_call_arg_is_error() {
    code!("fn f(o: &integer) { o = o + 1; } fn test() { x = 5; f(&x); print(\"{x}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`). Pass a `&` parameter WITHOUT `&` (`f(x)`, the reference comes from the parameter type); do not use `&` in an argument or sub-expression at pln87_amp_as_call_arg_is_error:1:58");
}

#[test]
fn pln87_amp_in_subexpr_is_error() {
    code!("fn test() { a = 5; b = &a + 1; print(\"{b}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`). Pass a `&` parameter WITHOUT `&` (`f(x)`, the reference comes from the parameter type); do not use `&` in an argument or sub-expression at pln87_amp_in_subexpr_is_error:1:28");
}

// @PLN87 B-Ref-AnnotationOnly — the SWEEP over `&`-position, not one cell.  The guard
// used to decide by peeking the token AFTER the `&`-operand: a `;`/`}` there meant "the
// whole RHS".  That proves nothing FOLLOWS the `&`, never that nothing PRECEDED it, so
// every shape where the `&` is the LAST operand of a larger expression compiled — incl.
// the rule's own named example, `x + &y`.  `pln87_amp_in_subexpr_is_error` missed them
// all because it puts the `&` at the HEAD (`b = &a + 1`), the one sub-expression
// position the peek did catch.  These five cover the positions it did not.
#[test]
fn pln87_amp_as_tail_operand_is_error() {
    code!("fn test() { a = 5; b = 1 + &a; print(\"{b}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`). Pass a `&` parameter WITHOUT `&` (`f(x)`, the reference comes from the parameter type); do not use `&` in an argument or sub-expression at pln87_amp_as_tail_operand_is_error:1:31");
}

// A COMPOUND assignment is not a bind site: `b += &a` mutates `b`, it does not give `b`
// a reference type, so the `&` has no binding to annotate.
#[test]
fn pln87_amp_as_compound_assign_rhs_is_error() {
    code!("fn test() { a = 3; b = 1; b += &a; print(\"{b}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`). Pass a `&` parameter WITHOUT `&` (`f(x)`, the reference comes from the parameter type); do not use `&` in an argument or sub-expression at pln87_amp_as_compound_assign_rhs_is_error:1:35");
}

// A block-final `1 + &a` — a tail VALUE, not a binding.  (A bare block-final `&a` keeps
// its own D-bind-7 message below; here the `&` is an operand, so it is the general ban.)
#[test]
fn pln87_amp_in_block_final_expression_is_error() {
    code!("fn tv(a: integer) -> integer { 1 + &a } fn test() { print(\"{tv(5)}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`). Pass a `&` parameter WITHOUT `&` (`f(x)`, the reference comes from the parameter type); do not use `&` in an argument or sub-expression at pln87_amp_in_block_final_expression_is_error:1:40");
}

// A struct-literal FIELD value — the L7 concern for a record rather than a vector: a
// closing `}` follows the operand, which is exactly what the old peek read as "the
// whole RHS terminates here".
#[test]
fn pln87_amp_in_struct_literal_field_is_error() {
    code!("struct S { x: integer } fn test() { a = 3; s = S { x: &a }; print(\"{s.x}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`). Pass a `&` parameter WITHOUT `&` (`f(x)`, the reference comes from the parameter type); do not use `&` in an argument or sub-expression at pln87_amp_in_struct_literal_field_is_error:1:59");
}

// A `return &a;` — the `;` terminates, but a return is not a binding either.  It already
// rejected before the head gate, via the D-bind-7 message rather than the general ban:
// the returned expression is parsed as its own statement, and that statement DOES begin
// with `&`, so the bare-reference guard is the one that fires.  "Discards the reference"
// is the accurate reading of a returned `&a`.  Pinned so the sweep stays a sweep.
#[test]
fn pln87_amp_in_return_statement_is_error() {
    code!("fn tr(a: integer) -> integer { return &a; } fn test() { print(\"{tr(5)}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`); a bare `&a` discards the reference. Drop it, or write `name = &a` to bind one at pln87_amp_in_return_statement_is_error:1:39");
}

// @PLN87 L7 — a reference cannot be smuggled into a data-structure literal: a `&` in a
// collection element hits the general-operator ban, keeping references from outliving
// their source.  (A `&T` struct-FIELD type is likewise rejected — "Attribute … needs
// type or definition" — so a reference cannot be stored in a heap record either.)
#[test]
fn pln87_l7_ref_in_vector_literal_is_error() {
    code!("fn test() { a = 3; v = [&a]; print(\"{v[0]}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`). Pass a `&` parameter WITHOUT `&` (`f(x)`, the reference comes from the parameter type); do not use `&` in an argument or sub-expression at pln87_l7_ref_in_vector_literal_is_error:1:28");
}

// @PLN87 D-bind-7 — the LAST position the VITAL rule (binding.md B-Ref-AnnotationOnly)
// did not cover: a bare `&a;` STATEMENT.  `&` binds a reference only as an assignment
// RHS; standing alone (or as a block-final value) it discards the reference, which the
// rule forbids — `&` may appear ONLY at a binding.  Caret points at the `&`.
#[test]
fn pln87_d_bind_7_bare_amp_statement_is_error() {
    code!("fn test() { a = 5; &a; print(\"{a}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`); a bare `&a` discards the reference. Drop it, or write `name = &a` to bind one at pln87_d_bind_7_bare_amp_statement_is_error:1:20");
}

#[test]
fn pln87_d_bind_7_bare_amp_field_statement_is_error() {
    code!("struct O { y: integer } fn test() { o = O { y: 1 }; &o.y; print(\"{o.y}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`); a bare `&a` discards the reference. Drop it, or write `name = &a` to bind one at pln87_d_bind_7_bare_amp_field_statement_is_error:1:53");
}

// A block-final `&a` (a function/block tail value) is likewise outside a binding —
// rejected, not silently a no-op return.
#[test]
fn pln87_d_bind_7_block_final_amp_is_error() {
    code!("fn mk() -> integer { a = 5; &a } fn test() { print(\"{mk()}\\n\"); }")
        .error("`&` is not a general operator — it binds a reference only as the whole right-hand side of an assignment (`a = &b`); a bare `&a` discards the reference. Drop it, or write `name = &a` to bind one at pln87_d_bind_7_block_final_amp_is_error:1:29");
}

// D-key-1 — a keyed range / partial-key subscript yields a `for`-only iterator
// (`Value::Iter`).  In a VALUE position (`x = coll[lo..hi]`) it used to panic — at
// parse time in `set_loop` (range) or at codegen "Iter should have been rewritten"
// (partial key).  Both now emit a clean diagnostic that aborts the compile.
#[test]
fn keyed_range_slice_in_value_position_is_error() {
    code!("struct Item { nr: integer, val: integer } struct DB { idx: index<Item[nr]> } fn test() { db = DB { idx: [ Item{nr:10,val:1} ] }; x = db.idx[10..=30]; }")
        .error("a keyed range slice is a `for`-loop iterator, not a value — iterate it directly (`for x in coll[lo..hi] { … }`) or materialise a vector with a comprehension (`[for x in coll[lo..hi] { x }]`) at keyed_range_slice_in_value_position_is_error:1:148")
        .warning("Variable x is never read at keyed_range_slice_in_value_position_is_error:1:133");
}

#[test]
fn keyed_partial_key_in_value_position_is_error() {
    code!("struct Item { nr: integer, label: text, val: integer } struct DB { idx: index<Item[nr, label]> } fn test() { db = DB { idx: [ Item{nr:10,label:\"a\",val:1} ] }; x = db.idx[10]; }")
        .error("a keyed partial-key match is a `for`-loop iterator, not a value — iterate it directly (`for x in coll[key] { … }`) or give every key field for a single-record lookup at keyed_partial_key_in_value_position_is_error:1:174")
        .warning("Variable x is never read at keyed_partial_key_in_value_position_is_error:1:163");
}

// loft#1450 `(N-Domain)` — a NULLABLE keyed collection still refuses a partial-key removal.
//
// `parse_key` answers an ITERATOR for a partial key (`m[1]` on a two-key kind is `m[1..=1]`),
// and the `(N-Domain)` widening must not wrap one: an iterator is not a value `(Col-Lookup)`
// types `τ?`, and a `?` on it reaches an assignment router that does not expect one — which
// silently dropped this refusal while the partial-key READ above stayed diagnosed, so the shape
// looked covered.  The dense twin is `keyed_partial_key_in_value_position_is_error`; this cell
// is the NULLABLE column, which nothing had.
#[test]
fn keyed_partial_key_removal_through_a_nullable_collection_is_error() {
    code!("struct Kk { a: integer, b: integer, v: integer } struct D { m: index<Kk[a, b]>? } fn test() { d = D { m: [ Kk{a:1,b:2,v:7} ] }; d.m[1] = null; }")
        .error("a keyed partial-key match is a `for`-loop iterator, not a value — iterate it directly (`for x in coll[key] { … }`) or give every key field for a single-record lookup at keyed_partial_key_removal_through_a_nullable_collection_is_error:1:135")
        .error("Cannot assign null to a partial-key lookup — provide all key fields to remove a single entry at keyed_partial_key_removal_through_a_nullable_collection_is_error:1:143");
}

// @PLN35 Phase 2 (F6 / M-Total): a slice pattern is length-constrained, hence non-total.
// A vector match is exhaustive only if its final arm is total (a `_` or a bare binding);
// a slice-only match with no such arm must be a static error, not a silent typed-null.
#[test]
fn vector_match_not_exhaustive() {
    code!("fn f(v: vector<integer>) -> integer { match v { [a] => a, [a, b] => a + b } }\nfn test() { _ = f([1]); }")
        .error("match on vector is not exhaustive — a slice pattern can fail (a length no arm matches); add a '_ =>' or a bare-binding final arm, or arms that together cover every length (`[]` and `[x, ..rest]`) at vector_match_not_exhaustive:1:78");
}

// @PLN35 Phase 3 (L3.7, P-Multi): comma-separated multi-pattern arms bind their captures from
// whichever variant matched.  A same-named capture joins across the patterns (`@FR-P-Alt-Same`);
// a name only some bind is `τ?` (`@FR-P-Alt-Diff`).  The value cells are in
// `tests/scripts/a-name-only-some-listed-patterns-bind-is-nullable.loft`.

// A same-named capture must have the SAME type in every listed pattern.
#[test]
fn multi_pattern_capture_type_mismatch() {
    code!("enum Rec { Ri { k: integer }, Rt { k: text } }\nfn f(r: Rec) -> integer { match r { Ri { k }, Rt { k } => k, _ => 0 } }")
        .error("multi-pattern arm: capture 'k' is text in this pattern but integer in the first — every listed pattern must bind the same captures at the same type at multi_pattern_capture_type_mismatch:2:55");
}

// A name only some listed patterns bind is `τ?`, null when another pattern matched (loft#1734).
#[test]
fn multi_pattern_partial_overlap() {
    code!("enum Rec { Ra { u: integer }, Rb { w: integer } }\nfn f(r: Rec) -> integer { match r { Ra { u }, Rb { w } => (u ?? 0) * 10 + (w ?? 0), _ => 0 } }")
        .expr("f(Ra { u: 3 }) * 100 + f(Rb { w: 4 })")
        .result(Value::Int(3004));
}

// A guard on a multi-pattern arm holds for whichever pattern matched (`@FR-P-Guard` ×
// `@FR-P-Multi`); it was refused as deferred work.  The value cells, the fall-through and a
// text capture are in `tests/scripts/a-guard-on-a-multi-pattern-arm-holds-for-the-pattern-that-matched.loft`.
#[test]
fn multi_pattern_guard_holds() {
    code!("enum Rec { Ra { k: integer }, Rb { k: integer } }\nfn f(r: Rec) -> integer { match r { Ra { k }, Rb { k } if k > 0 => k, _ => 0 } }")
        .expr("f(Rb { k: 4 }) * 100 + f(Ra { k: -3 })")
        .result(Value::Int(400));
}

// A field sub-pattern TESTS its field and captures nothing, so `Ra { i }, Rb { i: Sp }` binds `i`
// in one listed pattern only: `i` is `Sub?`, null when `Rb` matched.
#[test]
fn multi_pattern_subpattern_binds_no_capture() {
    code!("enum Sub { Sp, Sq }\nenum Rec { Ra { i: Sub }, Rb { i: Sub } }\nfn f(r: Rec) -> integer { match r { Ra { i }, Rb { i: Sp } => if i == null { 2 } else { 3 }, _ => 1 } }")
        .expr("f(Ra { i: Sq }) * 100 + f(Rb { i: Sp }) * 10 + f(Rb { i: Sq })")
        .result(Value::Int(321));
}

/// A sub-pattern in a LATER listed pattern may bind a name: the arm body reads it, null when
/// another pattern matched.
#[test]
fn a_capture_in_a_later_listed_patterns_sub_pattern_is_nullable() {
    code!("enum Sub { Sp { x: integer }, Sq }\nenum Rec { Ra { i: Sub, k: integer }, Rb { i: Sub, k: integer } }\nfn f(r: Rec) -> integer { match r { Ra { k }, Rb { i: Sp { x }, k } => k * 10 + (x ?? 0), _ => 0 } }")
        .expr("f(Ra { i: Sq, k: 1 }) * 100 + f(Rb { i: Sp { x: 7 }, k: 2 })")
        .result(Value::Int(1027));
}

// Union exhaustiveness: the listed variants are ALL covered by the multi-pattern
// arm, so a still-missing variant must be reported (not silently accepted).
#[test]
fn multi_pattern_union_not_exhaustive() {
    code!("enum Rec { Ra { k: integer }, Rb { k: integer }, Rc { k: integer } }\nfn f(r: Rec) -> integer { match r { Ra { k }, Rb { k } => k } }")
        .error("match on Rec is not exhaustive — missing: Rc; add the missing variants or a '_ =>' wildcard at multi_pattern_union_not_exhaustive:2:34");
}

// @PLN35 Phase 4 (L3.2, P-Alt): a single-element alternation `( V1 { f } | V2 { f } )`
// in a slice element position.  A same-named capture must unify across branches; a
// name in only some branches promotes to `option<T>` (Phase 4.2 — valid, not an
// error).  So the only capture-level errors are a type clash and an unknown variant.

// A same-named capture must unify across branches.
#[test]
fn alternation_capture_type_mismatch() {
    code!("enum Tk { Ai { n: integer }, At { n: text } }\nfn f(t: vector<Tk>) -> integer { match t { [ (Ai { n } | At { n }) ] => 0, _ => 1 } }")
        .error("alternation capture 'n' is text in one branch but integer in another at alternation_capture_type_mismatch:2:69");
}

// A bare lowercase name at an arm root binds nothing (`@FR-P-Cap` spells the catch-all
// `other: _`).  It is reported once, with that spelling: the arm is read as the catch-all, so
// its body's use of the name and the match's exhaustiveness add nothing.
#[test]
fn a_bare_lowercase_arm_name_names_the_binding_spelling() {
    code!(
        "enum N { Leaf { v: integer }, Ret { inner: N } }\n\
         fn f(n: N) -> integer { match n { Leaf { v } => v, other => f(other) } }"
    )
    .error(
        "'other' is not a variant of N — to bind the matched value, write `other: _` \
         at a_bare_lowercase_arm_name_names_the_binding_spelling:2:60",
    );
}

// Arms after the recovered one are not reported unreachable: the `_` was never written.
#[test]
fn arms_after_a_bare_lowercase_arm_name_are_not_unreachable() {
    code!(
        "enum Colour { Red, Green, Blue }\n\
         fn f(c: Colour) -> integer { match c { Red => 1, rest => 2, Green => 3 } }"
    )
    .error(
        "'rest' is not a variant of Colour — to bind the matched value, write `rest: _` \
         at arms_after_a_bare_lowercase_arm_name_are_not_unreachable:2:57",
    );
}

// An unknown variant in an alternation branch is a clean error (no panic).
#[test]
fn alternation_bad_variant() {
    code!("enum Tk { Id { n: text }, Str { n: text } }\nfn f(t: vector<Tk>) -> text { match t { [ (Id { n } | Nope { n }) ] => n, _ => \"y\" } }")
        .error("'Nope' is not a variant of Tk at alternation_bad_variant:2:61");
}

// @PLN35 Phase 6.3 — a literal slice element on a struct-enum with no `#lexeme` field is a
// clean error (not a panic): mark a field `#lexeme` or write the variant pattern.
#[test]
fn lexeme_missing() {
    code!("enum Token { Kw { name: text }, Num { value: integer } }\nfn f(v: vector<Token>) -> integer { match v { [ \"x\" ] => 1, _ => -1 } }")
        .error("Token has no `#lexeme` field a text literal can match — mark a field `#lexeme` or write the variant pattern at lexeme_missing:2:54");
}

// A literal whose type cannot match the (scalar) slice element type is rejected.
#[test]
fn slice_literal_type_mismatch() {
    code!("fn f(v: vector<integer>) -> integer { match v { [ \"x\" ] => 1, _ => -1 } }").error(
        "a text literal cannot match a integer slice element at slice_literal_type_mismatch:1:56",
    );
}

// An unknown `#`-annotation on an enum field is a clean error.
#[test]
fn unknown_field_annotation() {
    code!("enum Tok { V { #bogus f: text } }").error(
        "unknown field annotation `#bogus` (expected `#lexeme`) at unknown_field_annotation:1:24",
    );
}

// @PLN35 slice 1 — a scalar repetition `name:Type*` whose Type is not the vector's element
// type is rejected.
#[test]
fn scalar_rep_type_mismatch() {
    code!("fn f(v: vector<integer>) -> integer { match v { [ xs:text* ] => xs.len(), _ => -1 } }")
        .error("a scalar repetition `xs:text*` must match the vector's element type integer at scalar_rep_type_mismatch:1:59");
}

// `@FR-P-Rep-Scalar` — a scalar repetition is a typed rest, so a `..rest` after it is a SECOND
// variable-length part and refused like `[..a, ..b]` (loft#1736).  A non-literal tail is no
// longer refused: `a-scalar-repetition-is-a-typed-rest.loft` matches it.
#[test]
fn scalar_rep_rest_is_a_second_rest() {
    code!("fn f(v: vector<integer>) -> integer { match v { [ xs:integer*, .. ] => xs.len(), _ => -1 } }")
        .error("a slice pattern holds one variable-length part, and `..` is a second one after `xs:integer*` — the first already takes every element the fixed ones leave; drop one of them at scalar_rep_rest_is_a_second_rest:1:68");
}

// `@FR-P-Rest` — two rests: accepting the second dropped the first rest's binding without a word.
#[test]
fn two_rests_are_refused() {
    code!("fn f(v: vector<integer>) -> integer { match v { [ ..a, ..b ] => len(a) + len(b), _ => -1 } }")
        .error("a slice pattern holds one variable-length part, and `..b` is a second one after `..a` — the first already takes every element the fixed ones leave; drop one of them at two_rests_are_refused:1:61");
}

// @PLN35 slice 2 — a `{ field }` naming something that is not a field of the run variant.
#[test]
fn field_capture_unknown_field() {
    code!("enum Tok { Num { n: integer } }\nfn f(v: vector<Tok>) -> integer { match v { [ ( Num { nope } )* ] => 1, _ => -1 } }")
        .error("`nope` is not a field of Num at field_capture_unknown_field:2:61");
}

// `@FR-WF-Term` — a left-recursive sub-rule grammar (a cycle of calls that can run before any
// token is consumed) is a COMPILE error, not a runtime hang.
#[test]
fn subrule_left_recursion() {
    code!("enum Tok { Num { x: integer } }\nstruct Cur { src: vector<Tok>, pos: integer }\nstruct N { v: integer }\nfn expr(c: Cur) -> N? { match c { [ Num { x } ] => N { v: x }, [ e: expr ] => e, _ => null } }\nfn f(c: Cur) -> integer { r = match c { [ x: expr ] => x.v, _ => -1 }; r }")
        .error("sub-rule `expr` is left-recursive (expr -> expr): a cursor `match` invokes a sub-rule before consuming any input, so this cycle would recurse forever at subrule_left_recursion:4:69");
}

// `@FR-WF-Term` — a mutual cycle refused although a CALL precedes the recursion: a sub-rule may
// match without consuming, so only a fixed element counts as progress.
#[test]
fn subrule_left_recursion_through_a_rule() {
    code!("enum Tok { Num { x: integer }, Plus }\nstruct Cur { src: vector<Tok>, pos: integer }\nstruct N { v: integer }\nfn a(c: Cur) -> N? { match c { [ Num { x } ] => N { v: x }, [ l: b, Plus ] => l, _ => null } }\nfn b(c: Cur) -> N? { match c { [ x: a ] => x, [ Plus, y: a, z: a ] => N { v: y.v + z.v }, _ => null } }")
        .error("sub-rule `a` is left-recursive (a -> b -> a): a cursor `match` invokes a sub-rule before consuming any input, so this cycle would recurse forever at subrule_left_recursion_through_a_rule:5:37");
}

// `@FR-WF-Pure` — an invoked sub-rule must be pure: an arm that fails after the call is undone by
// resetting the cursor alone, so any observable effect of the call would leak.
#[test]
fn subrule_impure_rejected() {
    code!("enum Tok { Id { x: integer }, LP { x: integer } }\nstruct Cur { src: vector<Tok>, pos: integer }\nstruct N { v: integer }\nfn noisy(c: Cur) -> N? { print(\"hi\"); match c { [ Id { x } ] => N { v: x }, _ => null } }\nfn f(c: Cur) -> integer { r = match c { [ n: noisy ] => n.v, _ => -1 }; r }")
        .error("sub-rule `noisy` is not pure — a cursor `match` may invoke it speculatively (even when its arm is not taken) and backtrack over it, so its side effects would be observable; a sub-rule must only advance the cursor and return (no I/O, host mutation, or randomness) at subrule_impure_rejected:5:46");
}

// A user type may be named `T` (a name the stdlib uses as a generic type variable):
// verified as a real user program in tests/scripts/generic-typevar-name-usable.loft.
// The fix keys vector types by their element (not by a display name two distinct
// `T`s share), so a user `vector<T>` no longer reuses the marker's size-0 entry.

// Regression: the typedef keyword is `type`, not `typedef`. A typed declaration with an
// UNKNOWN type (`Foo x = 5`, or the common `typedef T = integer` typo) once PANICKED in
// `change_var_type` (`index 65535 into empty variables` — the no-variable sentinel) instead
// of diagnosing. The sentinel guard in `Function::change_var_type` makes it diagnose.
#[test]
fn unknown_type_typed_decl_diagnoses_not_panics() {
    code!("Foo x = 5")
        .error("Expect token = at unknown_type_typed_decl_diagnoses_not_panics:1:6")
        .error(
            "Expect constants to be in upper case style at \
             unknown_type_typed_decl_diagnoses_not_panics:1:6",
        )
        .error("Expect token ; at unknown_type_typed_decl_diagnoses_not_panics:1:10");
}

// `@FR-H-ConstRecord` — a struct constant holds what a constant vector's element holds: a
// field that holds a record is refused at the declaration, with a function of no arguments
// named as the cure.
#[test]
fn struct_constant_with_a_nested_record_rejected() {
    code!("struct Point { x: integer } struct Line { a: Point, b: integer } L = Line { a: Point { x: 1 }, b: 2 }; fn test() { assert(L.b == 2, \"b\"); }")
        .error(
            "constant 'L' has a nested record in `Line.a`, which a constant cannot hold — a \
             struct constant is pre-built in the constant store from its literal fields, and \
             anything they do not describe reads back empty.  Use a zero-argument function \
             instead: `fn l() -> Line { … }`, then call `l()` at \
             struct_constant_with_a_nested_record_rejected:1:103",
        );
}

// loft#1090 — a vector constant the constant store cannot pre-build is refused at the
// declaration.  It has no fallback: the use site references the pre-built store
// (`OpConstRef`) rather than re-running the initialiser, so an unreported failure reads
// `null` at every reference instead of merely being slower.  A call is the residue the
// fold cannot reduce — `BASE + 1` and `"a" + "b"` are folded and build normally.
#[test]
fn unbuildable_vector_constant_rejected() {
    code!(
        "fn seven() -> integer { 7 }\nC = [seven(), 42];\nfn test() { assert(len(C) == 2, \"n\"); }"
    )
    .error(
        "constant 'C' is built from an element value that is only known at run time, or a \
         field of a kind a constant cannot hold — its elements are pre-built in the \
         constant store from their literal fields, and anything they do not describe reads \
         back empty.  Use a zero-argument function instead: `fn c() -> vector<integer> \
         { … }`, then call `c()` at unbuildable_vector_constant_rejected:2:19",
    );
}

// A text constant builds its value in ONE work buffer, and a constant is pasted at every
// reference — so the paste re-points that buffer onto one the using function owns
// (`rebind_constant_buffer`).  An initialiser that needs more than one buffer, such as a
// constant referenced twice, has no single buffer to re-point; before this it panicked the
// parser inside a formatted string and returned a doubled value (`q2qq2q`) through a local.
// Refuse it at the declaration and name the idiom that does work.
#[test]
fn multi_buffer_text_constant_rejected() {
    code!("B = \"q\"; A = B + \"{1 + 1}\" + B; fn test() { a = A; }")
        .error(
            "text constant 'A' is assembled in a way that cannot be pasted at a use site — a \
         constant is inlined at every reference, and this initialiser builds its value \
         across more than one buffer.  Use a zero-argument function instead: \
         `fn a() -> text { … }`, then call `a()` at multi_buffer_text_constant_rejected:1:32",
        )
        .warning("Variable a is never read at multi_buffer_text_constant_rejected:1:48");
}

// A pass-1 LEFTOVER binding must not be reported as an unread variable.
//
// Pass 1 could not resolve the match subject — a FORWARD-declared callee is enough, no
// recursion needed — so it bound the arm to a plain variable named after the field. Pass
// 2, with the callee resolved, bound the arm to its `_mv_<field>` variable and read THAT.
// Variables persist across passes, so the abandoned pass-1 binding survived with
// `uses == 0` and warned about a name the program plainly does read. loft#661 fixed the
// half where the leftover kept an `Unknown` type; this is the half where it got a real
// one, so that test could not see it.
//
// It matters beyond noise: `LOFT_DENY_WARNINGS=1` gates library CI, so a false warning
// fails a build for code that is correct.
#[test]
fn pass1_leftover_binding_is_not_reported_unread() {
    code!(
        "enum LB { LbNil, LbHolder { items: vector<u8> } }
fn fwd() -> LB {
    e = seed();
    match e { LbHolder { items } => { items += [121]; assert(len(items) == 2, \"x\"); }, _ => { } };
    return e;
}
fn seed() -> LB { return LbHolder { items: [120] }; }
fn test() { match fwd() { LbHolder { items } => { assert(len(items) == 2, \"read\"); }, _ => { } }; }"
    );
}

// The other side of the same predicate: a local the body really never reads still warns,
// and so does an unread PARAMETER. A parameter is declared in the SIGNATURE, so "never
// appears in the body" is exactly what an unread one looks like — the leftover exemption
// must not swallow it.
#[test]
fn genuinely_unread_local_and_parameter_still_warn() {
    code!(
        "fn takes(a: integer, b: integer) -> integer { return a; }
fn test() {
    unused = 42;
    used = takes(1, 2);
    assert(used == 1, \"used\");
}"
    )
    .warning("Parameter b is never read at genuinely_unread_local_and_parameter_still_warn:1:46")
    .warning(
        "Variable unused is never read at genuinely_unread_local_and_parameter_still_warn:3:13",
    );
}

// A method's receiver is not an unread parameter: the name `self` is what makes the function
// a method, so neither cure (drop it, name it `_self`) exists.  A dispatch default that answers
// without its receiver is silent; an unread parameter BESIDE `self` still warns.
#[test]
fn an_unread_receiver_does_not_warn() {
    code!(
        "enum Shape { Circle { r: float }, Dot { n: integer } }
fn area(self: Circle) -> float { self.r }
fn area(self: Shape) -> float { 0.5 }
fn bump(self: Shape, by: integer) -> integer { 1 }
fn test() {
    s: Shape = Dot { n: 1 };
    c: Shape = Circle { r: 2.0 };
    assert(s.area() == 0.5 && c.area() == 2.0 && s.bump(3) == 1, \"dispatch\");
}"
    )
    .warning("Parameter by is never read at an_unread_receiver_does_not_warn:4:47");
}

// formal/binding.md B-Ref-Reshape — removing from a container while a reference into it is
// OPEN is REFUSED AT COMPILE TIME (maker, 2026-08-05: "The removal of anything from a
// structure (vector for example) that has an open & relation (for us an edge case) should be
// forbidden on compile time").  Together with B-Ref-Alias — a `&` writes through in ALL cases
// — that makes the pair total with no runtime machinery: the one shape where a reference could
// not write through is rejected before it runs.  loft#779; the boundary these are drawn from
// is doc/claude/plans/130-element-view-invalidation/probes/40-reshape-refusal/.
//
// Every REFUSED case below compiled and silently dropped the write before the fix; the
// POSITIVE cases at the end are the ones the refusal must not swallow.

/// B-Ref-Reshape (a) — a removal after the linked element, in the link's block, moves nothing
/// of it: the link is followed and the write lands (@C191, @PLN236 C13 step 5).
#[test]
fn b_ref_reshape_removal_after_an_open_amp_link_is_followed() {
    code!(
        "struct Box { n: integer } \
         fn moved() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           c = &v[0]; v.remove(2); c.n = 99; v[0].n }"
    )
    .expr("moved()")
    .result(Value::Int(99));
}

/// B-Ref-Reshape (b) — the linked element MOVES (index 2 → 1): the compiler moves the link's
/// position beside the removal, so the write reaches the element at its new place (@C191,
/// @PLN236 C13 step 5).
#[test]
fn b_ref_reshape_removal_moving_linked_element_is_followed() {
    code!(
        "struct Box { n: integer } \
         fn moved() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           c = &v[2]; v.remove(0); c.n = 99; v[1].n }"
    )
    .expr("moved()")
    .result(Value::Int(99));
}

/// `@FR-B-Ref-Reshape` (c) — the removal is in the CALLEE, through a `&` parameter (loft#779's
/// repro): the element handed beside its container follows it, so the write lands.
#[test]
fn b_ref_reshape_callee_removal_under_amp_param_follows_the_element() {
    code!(
        "struct Box { n: integer } \
         fn shift(target: &Box, all: &vector<Box>) { all.remove(0); target.n = 99; } \
         fn test() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           shift(v[2], v); v[1].n * 10 + len(v) }"
    )
    .result(Value::Int(992))
    .advice(
        "`&` on parameter `target` only slows it down here — a `&`-reference is \
         double-indirect on every access, and field mutation already propagates to \
         the caller without it at b_ref_reshape_callee_removal_under_amp_param_follows_the_element:1:70",
    );
}

/// `@FR-B-Ref-Reshape` (d) — the same call with the `&` DROPPED from the view parameter.  A
/// plain struct parameter aliases the caller's element exactly as a `&` one does, so it follows
/// the element as the `&` one does: taking `warn_redundant_amp`'s advice changes no answer.
#[test]
fn b_ref_reshape_callee_removal_under_plain_param_follows_the_element() {
    code!(
        "struct Box { n: integer } \
         fn shift(target: Box, all: &vector<Box>) { all.remove(0); target.n = 99; } \
         fn test() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           shift(v[2], v); v[1].n * 10 + len(v) }"
    )
    .result(Value::Int(992));
}

/// B-Ref-Reshape (e) — the removal is TWO calls down.
///
/// `removed_ref_params` closes over the call graph rather than looking one frame deep, so
/// extracting the removal into a helper does not make the refusal disappear.  Without the
/// closure this is the shape that would let a refactor silently reinstate the lost write.
#[test]
fn b_ref_reshape_removal_two_frames_down_is_error() {
    code!(
        "struct Box { n: integer } \
         fn inner(all: &vector<Box>) { all.remove(0); } \
         fn shift(target: &Box, all: &vector<Box>) { inner(all); target.n = 99; } \
         fn test() { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           shift(v[2], v); print(\"{v[1].n}\\n\"); }"
    )
    .error(
        "cannot pass both `v` and a reference into it to `shift` — `shift` removes from `all`, \
         which renumbers the remaining elements while `target` still references one, so a write \
         through `target` would be lost. Pass the INDEX instead and read the element again \
         after the removal at b_ref_reshape_removal_two_frames_down_is_error:1:1",
    )
    .advice(
        "`&` on parameter `target` only slows it down here — a `&`-reference is \
         double-indirect on every access, and field mutation already propagates to \
         the caller without it at b_ref_reshape_removal_two_frames_down_is_error:1:117",
    );
}

/// B-Ref-Reshape (f) — a `&` link in this frame, and the removal one call down.
///
/// Neither half is visible to the other on its own: the caller sees no removal, the callee sees
/// no link.  The fact that closes the gap is *"this callee removes from `&` parameter k"*.
#[test]
fn b_ref_reshape_callee_removal_under_local_amp_link_is_error() {
    code!(
        "struct Box { n: integer } \
         fn drop_last(all: &vector<Box>) { all.remove(2); } \
         fn test() { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           c = &v[0]; drop_last(v); c.n = 99; print(\"{v[0].n}\\n\"); }"
    )
    .error(
        "cannot call `drop_last` while `c` references a place inside `v` — `drop_last` would \
         remove from `v`, and a removal renumbers the remaining elements, so a write through \
         `c` would no longer reach the element it names. Move the call after the last use of \
         `c`, or bind without `&` to work on a copy at \
         b_ref_reshape_callee_removal_under_local_amp_link_is_error:1:1",
    );
}

/// B-Ref-Reshape (f2) — the container is held in a FIELD, and it GROWS.
///
/// `c = &b.v[0]` references a place inside `b.v`, and the append moves every element of it, so
/// this is the same refusal `c = &v[0]; v += [x]` gets on a plain local.  It COMPILED until
/// 2026-09-17, while a `remove` from that same field was refused — the rule's answer depended on
/// where the container happened to be stored, which is not a distinction `(B-Ref-Reshape)` draws.
///
/// The cause was not the rule but the walk's reach: a growth names its container by field NUMBER
/// (`OpNewRecord(b, tp, 1)`) and a view carries a byte OFFSET, `Stores::field_position` is what
/// converts between them, and the refusal walk ran with no store — so `grown_containers` left
/// every field-qualified growth uncollected.  The materialise walk always had the store, which is
/// why that side copied the link and told the author while this side said nothing.
///
/// The index is returned by a call, which the compiler does not evaluate again, so the link
/// cannot be bound again after the growth (`@FR-B-Ref-Reshape`, @C191): bound by a projection
/// over locals it follows its element.
#[test]
fn b_ref_reshape_growth_of_a_field_container_under_amp_link_is_error() {
    code!(
        "struct Box { n: integer } \
         struct Bag { v: vector<Box>, tag: integer } \
         fn at(i: integer) -> integer { i } \
         fn test() { b = Bag { v: [Box { n: 11 }, Box { n: 22 }], tag: 0 }; \
           c = &b.v[at(0)]; b.v += [Box { n: 33 }]; c.n = 99; print(\"{b.v[0].n}\\n\"); }"
    )
    .error(
        "cannot grow `b` while `c` references a place inside it — a container that outgrows its \
         allocation moves every element, so a write through `c` would no longer reach the \
         element it names. Move it after the last use of `c`, or bind without `&` to work on a \
         copy at b_ref_reshape_growth_of_a_field_container_under_amp_link_is_error:1:1",
    );
}

/// B-Ref-Reshape (f3) — a `&` link to a whole COLLECTION, and the base is REASSIGNED.
///
/// `d = &cv.data` is a reference TO the container, so three of `(B-Disturb)`'s four events spare
/// it — the slot it names is repointed by a growth and re-read.  The fourth does not: giving `cv`
/// a new value leaves that slot with nothing to point at.  It was MATERIALISED with an advice
/// until 2026-09-24, where the record spelling (`p = &o.r`) and the scalar one (`p = &o.r.n`,
/// D-bind-56) of the same program were refused — and `(B-Ref-Reshape)` is explicit that a copy is
/// the one answer a `&` may not be given: *"loft will not quietly downgrade the reference to a
/// copy"*.
///
/// The cause was a fourth spelling of *"did the author write `&`?"*.  The refusal gate asked
/// `is_amp_link` (the unlowered struct projection) and `is_place_link` (the `RefVar` local a
/// scalar or text place lowers to); a COLLECTION link is neither, and carries a marker of its own
/// — `is_amp_container_link`, which the materialise walk already read two thousand lines up to
/// spare the link from its own container's growth.  The parser's note beside `amp_container_link`
/// had written the question down as open and named the rules' answer to it.
///
/// Radius, measured: TWO cells tree-wide and ZERO published libraries
/// (`revalidate_libs_local.sh` stayed 42/42 against a current index).  The cells are the
/// control this replaces, in `a-link-to-a-whole-container-survives-that-containers-growth.loft`,
/// and `doc/claude/plans/157-native-4x-drawing/bytecode-comparisons/V-n-view-def-header-cells.loft`.
///
/// ⚠ The second one was found by a SIBLING's gate, not by me, and that is the lesson in this
/// entry.  The first measurement said "one corpus cell" and had walked `tests/scripts/*.loft`
/// plus the published libraries — which is not the radius but the radius of that instrument:
/// a test binary reads `.loft` files outside `tests/scripts` too, and `doc/` holds 1376 of
/// them.  A REFUSAL's radius is every `.loft` in the tree, and the sweep that answers it is
/// cheap because the refusal names itself: pre-filter to files containing a `&` bind
/// (`grep -rlE '=[[:space:]]*&[a-zA-Z_]' --include='*.loft'` — 110 of 3867), compile each with
/// both binaries and count this message.  Done that way the answer is two, and the control
/// binary must be given `--path`, or it loads no stdlib and every file scores zero.
#[test]
fn b_ref_reshape_reassignment_of_a_container_link_base_is_error() {
    code!(
        "struct Cv { w: integer, data: vector<integer> } \
         fn test() { cv = Cv { w: 0, data: [1, 2] }; \
           d = &cv.data; cv = Cv { w: 9, data: [5, 6, 7] }; print(\"{len(d)}\\n\"); }"
    )
    .error(
        "cannot give `cv` a new value while `d` references a place inside it — `d` names a place \
         inside `cv`, and replacing `cv` leaves that place with nothing to point at. Move it \
         after the last use of `d`, or bind without `&` to work on a copy at \
         b_ref_reshape_reassignment_of_a_container_link_base_is_error:1:1",
    );
}

/// H-View-Drop (a) — a PLAIN view of a droppable element, container GROWS.
///
/// `(B-View)` would hand `e` its own copy, and a copy of a value that owns a droppable is a second
/// structure on one resource.  Measured before the fix on both backends as `M1 M2 R1 D1 D1 D2` —
/// id 1 released TWICE, with only `advice` — so `(H-View-Drop)` refuses the disturbance instead.
///
/// The REASON differs from the `&` family above and is pinned here deliberately: a plain view never
/// wrote through to its container, so "a write would no longer reach the element" is that
/// population's sentence, not this one's.
#[test]
fn h_view_drop_growth_under_a_plain_droppable_view_is_error() {
    code!(
        "struct H { id: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         struct Bag { v: vector<H>, tag: integer } \
         fn test() { b = Bag { v: [H { id: 1 }], tag: 0 }; \
           e = b.v[0]; b.v += [H { id: 2 }]; print(\"{e.id}\\n\"); }"
    )
    .error(
        "cannot grow `b` while `e` references a place inside it — `e` would be given its own copy \
         of `H`, and a copy of a value that owns a resource is a second structure releasing that \
         resource a second time. Move it after the last use of `e`, or read `H` where it lives at \
         h_view_drop_growth_under_a_plain_droppable_view_is_error:1:1",
    );
}

/// H-View-Drop (b) — the same view, container RESHAPED.  One sentence per event, one verdict.
#[test]
fn h_view_drop_removal_under_a_plain_droppable_view_is_error() {
    code!(
        "struct H { id: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         struct Bag { v: vector<H>, tag: integer } \
         fn test() { b = Bag { v: [H { id: 1 }, H { id: 2 }], tag: 0 }; \
           e = b.v[1]; b.v.remove(0); print(\"{e.id}\\n\"); }"
    )
    .error(
        "cannot remove from `b` while `e` references a place inside it — `e` would be given its \
         own copy of `H`, and a copy of a value that owns a resource is a second structure \
         releasing that resource a second time. Move it after the last use of `e`, or read `H` \
         where it lives at h_view_drop_removal_under_a_plain_droppable_view_is_error:1:1",
    );
}

/// H-View-Drop (c) — the BASE is reassigned, `(B-Disturb)`'s fourth event.  Measured before the fix
/// as `M1 D1 R1 D1`: released at the rebind, and again at scope end.
#[test]
fn h_view_drop_reassigned_base_under_a_plain_droppable_view_is_error() {
    code!(
        "struct H { id: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         struct Bag { v: vector<H>, tag: integer } \
         fn test() { b = Bag { v: [H { id: 1 }], tag: 0 }; \
           e = b.v[0]; b = Bag { v: [], tag: 9 }; print(\"{e.id}\\n\"); }"
    )
    .error(
        "cannot give `b` a new value while `e` references a place inside it — `e` would be given \
         its own copy of `H`, and a copy of a value that owns a resource is a second structure \
         releasing that resource a second time. Move it after the last use of `e`, or read `H` \
         where it lives at h_view_drop_reassigned_base_under_a_plain_droppable_view_is_error:1:1",
    );
}

/// H-View-Drop (d) — the droppable is NESTED two deep, and the viewed element's own type owns
/// nothing directly.  This is the cell that says the gate is `type_owns_droppable_anywhere`, which
/// follows members at any depth, and not the element type spelled at the view.
#[test]
fn h_view_drop_growth_under_a_nested_droppable_view_is_error() {
    code!(
        "struct H { id: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         struct Inner { h: H } \
         struct Holder { inners: vector<Inner>, tag: integer } \
         fn test() { o = Holder { inners: [Inner { h: H { id: 1 } }], tag: 0 }; \
           e = o.inners[0]; o.inners += [Inner { h: H { id: 2 } }]; print(\"{e.h.id}\\n\"); }"
    )
    .error(
        "cannot grow `o` while `e` references a place inside it — `e` would be given its own copy \
         of `Inner`, and a copy of a value that owns a resource is a second structure releasing \
         that resource a second time. Move it after the last use of `e`, or read `Inner` where it \
         lives at h_view_drop_growth_under_a_nested_droppable_view_is_error:1:1",
    );
}

/// `@FR-B-Ref-Reshape` (@C193) — a callee that only appends, under a `&` link to an element of
/// a droppable it grows: the link is bound again after the call and names its element, so the
/// write through it lands and each resource is released once (`v[0]` becomes 7, two records).
#[test]
fn b_ref_reshape_callee_growth_under_an_amp_link_follows_the_element() {
    code!(
        "struct H { id: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         fn vgrow(v: &vector<H>, n: integer) { v += [H { id: n }]; } \
         fn test() -> integer { v: vector<H> = [H { id: 1 }]; \
           e = &v[0]; vgrow(v, 2); e.id = 7; v[0].id * 10 + len(v) }"
    )
    .result(Value::Int(72));
}

/// `@FR-B-Ref-Reshape` (@C187) — a function-value parameter handed only named readers answers
/// with them, whatever integer constant the program writes in a branch.  A function value is
/// spelled as its definition's number, so a constant equal to `walk`'s number used to mark
/// `walk` as taken as a value: its `visit` could then hold any function and `named` was
/// refused.  The number is read from the compiler, so the guard holds when definitions are
/// renumbered.  Refused on main @ 2026.12.20261209 (`k` = 914); 14 * 1000 + 101 here.
#[test]
fn b_ref_reshape_a_constant_equal_to_a_definitions_number_takes_nothing() {
    let prog = |k: &str| {
        format!(
            "struct El {{ v: integer, t: text }} \
             struct Hold {{ els: vector<El> }} \
             fn count(h: Hold, k: integer) -> integer {{ len(h.els) + k }} \
             fn first(h: Hold, k: integer) -> integer {{ h.els[0].v * 10 + k }} \
             fn walk(h: Hold, k: integer, visit: fn(Hold, integer) -> integer) -> integer {{ \
               if k > 0 {{ walk(h, k - 1, visit) }} else {{ visit(h, 1) }} }} \
             fn named(e: El, h: Hold) -> integer {{ \
               r = walk(h, 2, count) + walk(h, 0, first); e.v += 100; r }} \
             fn test() -> integer {{ \
               a = Hold {{ els: [El {{ v: 1, t: \"one\" }}, El {{ v: 2, t: \"two\" }}] }}; \
               k = if len(a.els) > 1 {{ {k} }} else {{ 2 }}; \
               named(a.els[0], a) * 1000 + a.els[0].v + k - {k} }}"
        )
    };
    // The stdlib as `code!` loads it (tests/common `cached_default`), so the numbers agree.
    let mut p = loft::parser::Parser::new();
    if !loft::startup_cache::warm_load_stdlib(&mut p, "default") {
        p.parse_dir("default", true, false).unwrap();
    }
    p.parse_str(&prog("0"), "walk_number", false);
    let walk = p.data.def_nr("n_walk");
    assert_ne!(walk, u32::MAX, "the probe defines `walk`");
    code!(&prog(&walk.to_string())).result(Value::Int(14101));
}

/// D-bind-48 (b) — the same growth one frame down, under a PLAIN view of a droppable.  This is
/// `(H-View-Drop)`'s population reached through the same walk, and it gets its own reason: the
/// copy itself is the fault, not a lost write.
#[test]
fn b_ref_reshape_callee_growth_under_a_droppable_view_is_error() {
    code!(
        "struct H { id: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         struct Bag { v: vector<H>, tag: integer } \
         fn grow(b: Bag, n: integer) { b.v += [H { id: n }]; } \
         fn test() { b = Bag { v: [H { id: 1 }], tag: 0 }; \
           e = b.v[0]; grow(b, 2); print(\"{e.id}\\n\"); }"
    )
    .error(
        "cannot call `grow` while `e` references a place inside `b` — `grow` would grow `b`, so \
         `e` would be given its own copy of `H`, and a copy of a value that owns a resource is a \
         second structure releasing that resource a second time. Move the call after the last use \
         of `e`, or read `H` where it lives at \
         b_ref_reshape_callee_growth_under_a_droppable_view_is_error:1:1",
    );
}

/// D-bind-48 (c) — the growth TWO frames down.  `disturbed_params_map` closes over the call
/// graph, so depth must not change the answer: without the closure, extracting the append into
/// one more helper makes the refusal disappear.  The message names the callee the frame CALLS
/// (`outer`), not the one that does the growing.
#[test]
fn b_ref_reshape_callee_growth_two_frames_down_is_error() {
    code!(
        "struct H { id: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         struct Bag { v: vector<H>, tag: integer } \
         fn inner(b: Bag, n: integer) { b.v += [H { id: n }]; } \
         fn outer(b: Bag, n: integer) { inner(b, n); } \
         fn test() { b = Bag { v: [H { id: 1 }], tag: 0 }; \
           e = b.v[0]; outer(b, 2); print(\"{e.id}\\n\"); }"
    )
    .error(
        "cannot call `outer` while `e` references a place inside `b` — `outer` would grow `b`, so \
         `e` would be given its own copy of `H`, and a copy of a value that owns a resource is a \
         second structure releasing that resource a second time. Move the call after the last use \
         of `e`, or read `H` where it lives at \
         b_ref_reshape_callee_growth_two_frames_down_is_error:1:1",
    );
}

/// D-bind-48 (d) — a callee's REMOVAL from a FIELD of its parameter.  The removal half was
/// already meant to reach across a frame, and this is the shape it missed: `removed_ref_params`
/// keys on `OpRemoveVector(arg0)` / `OpRemove(arg1)` over a bare `Var` typed `RefVar`, so
/// `b.v.remove(0)` — a removal from a field of `b` — was collected by nothing.
///
/// It is the cell that corrects `heap-history.md` D-heap-11's Boundary paragraph, which claimed a
/// callee's removal already refused while only its growth did not.  Neither did.
#[test]
fn b_ref_reshape_callee_removal_from_a_field_is_error() {
    code!(
        "struct H { id: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         struct Bag { v: vector<H>, tag: integer } \
         fn shrink(b: Bag) { b.v.remove(0); } \
         fn test() { b = Bag { v: [H { id: 1 }, H { id: 2 }], tag: 0 }; \
           e = b.v[0]; shrink(b); print(\"{e.id}\\n\"); }"
    )
    .error(
        "cannot call `shrink` while `e` references a place inside `b` — `shrink` would remove \
         from `b`, so `e` would be given its own copy of `H`, and a copy of a value that owns a \
         resource is a second structure releasing that resource a second time. Move the call \
         after the last use of `e`, or read `H` where it lives at \
         b_ref_reshape_callee_removal_from_a_field_is_error:1:1",
    );
}

/// D-bind-48 (e) — the view is bound and used inside a LOOP, disturbed by a callee on every
/// pass.  `matrix_axes` named `loop` as an axis the control guard did not reach, and a bind
/// re-made each iteration is a different lowering from one made once, so the verdict is worth
/// pinning rather than assuming from the straight-line cell.
#[test]
fn b_ref_reshape_callee_growth_in_a_loop_is_error() {
    code!(
        "struct H { id: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         struct Bag { v: vector<H>, tag: integer } \
         fn grow(b: Bag, n: integer) { b.v += [H { id: n }]; } \
         fn test() { b = Bag { v: [H { id: 1 }], tag: 0 }; \
           for i in 0..2 { e = b.v[0]; grow(b, i + 2); print(\"{e.id}\\n\"); } }"
    )
    .error(
        "cannot call `grow` while `e` references a place inside `b` — `grow` would grow `b`, so \
         `e` would be given its own copy of `H`, and a copy of a value that owns a resource is a \
         second structure releasing that resource a second time. Move the call after the last use \
         of `e`, or read `H` where it lives at b_ref_reshape_callee_growth_in_a_loop_is_error:1:1",
    );
}

/// D-bind-48 (f) — the container is KEYED.  `(B-Disturb)` names "a keyed add" as a growth
/// alongside an append, so the callee reach has to cover it; this was the one cell whose verdict
/// was genuinely uncertain before it was run.
///
/// The type in the message is `H?`, not `H`: `@FR-Col-Lookup` gives a keyed point lookup its `?`
/// (loft#1450), so the view's own type carries it.  That is the lookup's nullability surfacing,
/// not a second type.
#[test]
fn b_ref_reshape_callee_keyed_growth_is_error() {
    code!(
        "struct H { id: integer, k: integer } \
         operator drop(self: H) { print(\"D{self.id}\"); } \
         struct HBag { h: hash<H[k]>, tag: integer } \
         fn hgrow(b: HBag, n: integer) { b.h += [H { id: n, k: n }]; } \
         fn test() { b = HBag { h: [H { id: 1, k: 1 }], tag: 0 }; \
           e = b.h[1]; hgrow(b, 2); print(\"{e.id}\\n\"); }"
    )
    .error(
        "cannot call `hgrow` while `e` references a place inside `b` — `hgrow` would grow `b`, so \
         `e` would be given its own copy of `H?`, and a copy of a value that owns a resource is a \
         second structure releasing that resource a second time. Move the call after the last use \
         of `e`, or read `H?` where it lives at b_ref_reshape_callee_keyed_growth_is_error:1:1",
    );
}

/// B-Ref-Reshape (g2) — the SAME refusal on every keyed kind, because the `&` marker that
/// gates it is set from the SOURCE type and a keyed lookup now has two spellings.
///
/// `@FR-Col-Lookup` gives a keyed point lookup its `?` (loft#1450), so `c = &s[30]` sources
/// `Optional(Reference(Elm))` where it used to source `Reference(Elm)`.  `set_amp_link` tested
/// the bare spelling, answered no, and never set the marker — and the marker is what all FOUR
/// reshape refusals read (`scopes.rs` for removal / reassign / callee-removal, and the rekey
/// arm of `note_key_field_write`).  One unpeeled `matches!` therefore silenced the whole rule
/// for keyed views while every existing cell — all written against a VECTOR view, which no
/// widening touches — kept passing.  That is @PLN130 F9's own warning made real: *"the
/// alternative is not a lesser `&`, it is a SILENT one"*.
///
/// So the axis these cells add is the RECEIVER KIND, not the message: the message is identical
/// and deliberately so.  A widening that reaches only one kind would leave the others green.
#[test]
fn b_ref_reshape_rekey_through_amp_link_on_a_hash_is_error() {
    code!(
        "struct Elm { key: integer, tag: integer } \
         fn test() { s: hash<Elm[key]> = [Elm { key: 10, tag: 111 }, Elm { key: 30, tag: 333 }]; \
           c = &s[30]; c.key = 5; print(\"{len(s)}\\n\"); }"
    )
    .error(
        "cannot write the key field `key` through `c` — `key` is one of `s`'s keys, and changing \
         it would leave the element reachable by no key, so the write cannot reach `s`. \
         Re-insert with `s[key] = value`, or bind without `&` to work on a copy at \
         b_ref_reshape_rekey_through_amp_link_on_a_hash_is_error:1:152",
    );
}

/// B-Ref-Reshape (g3) — `index`, the kind that is BOTH a tree and a hash table.
#[test]
fn b_ref_reshape_rekey_through_amp_link_on_an_index_is_error() {
    code!(
        "struct Elm { key: integer, tag: integer } \
         fn test() { s: index<Elm[key]> = [Elm { key: 10, tag: 111 }, Elm { key: 30, tag: 333 }]; \
           c = &s[30]; c.key = 5; print(\"{len(s)}\\n\"); }"
    )
    .error(
        "cannot write the key field `key` through `c` — `key` is one of `s`'s keys, and changing \
         it would leave the element reachable by no key, so the write cannot reach `s`. \
         Re-insert with `s[key] = value`, or bind without `&` to work on a copy at \
         b_ref_reshape_rekey_through_amp_link_on_an_index_is_error:1:153",
    );
}

/// B-Ref-Reshape (g4) — `spatial`, where the key is a COORDINATE AXIS and there are two of them.
///
/// Load-bearing beyond repetition: the message names the single axis written (`x`), so this cell
/// says the refusal is per-key-field rather than per-collection, and it is the only cell whose
/// receiver reaches the lookup through the `Radix` arm.
#[test]
fn b_ref_reshape_rekey_a_coordinate_axis_through_amp_link_is_error() {
    code!(
        "struct Pt { x: integer, y: integer, v: integer } \
         fn test() { s: spatial<Pt[x, y]> = [Pt { x: 1, y: 2, v: 7 }]; \
           c = &s[1, 2]; c.x = 9; print(\"{len(s)}\\n\"); }"
    )
    .error(
        "cannot write the key field `x` through `c` — `x` is one of `s`'s keys, and changing \
         it would leave the element reachable by no key, so the write cannot reach `s`. \
         Re-insert with `s[key] = value`, or bind without `&` to work on a copy at \
         b_ref_reshape_rekey_a_coordinate_axis_through_amp_link_is_error:1:133",
    );
}

/// B-Ref-Reshape (g4b) — the receiver's OWN `?`, which is a second column and not the same one.
///
/// `s: sorted<Elm[key]>?` reaches the marker through `@FR-N-Domain` rather than
/// `@FR-Col-Lookup`: an ABSENT collection has no entry to answer with, so the lookup is `τ?`
/// whatever the key.  Two different rules, the same `Optional(Reference(Elm))` source type, and
/// so the same unpeeled `matches!` swallowed both — but this column was ALREADY silent before
/// the `(Col-Lookup)` widening existed, because a nullable receiver has always produced the
/// wrapped spelling.  Measured on a sibling tree with both keyed `receiver_optional` wraps
/// disabled: still silent, so the widening did not cause it and could not have.
///
/// Kept as its own cell for that reason: the dense column and the nullable column broke at
/// different times for different reasons and are only closed by the same line.  Sharing one
/// cell would let a future narrowing of the peel close one and reopen the other in silence.
#[test]
fn b_ref_reshape_rekey_through_amp_link_on_a_nullable_receiver_is_error() {
    code!(
        "struct Elm { key: integer, tag: integer } \
         fn test() { s: sorted<Elm[key]>? = [Elm { key: 10, tag: 111 }, Elm { key: 30, tag: 333 }]; \
           c = &s[30]; c.key = 5; print(\"{len(s?)}\\n\"); }"
    )
    .error(
        "cannot write the key field `key` through `c` — `key` is one of `s`'s keys, and changing \
         it would leave the element reachable by no key, so the write cannot reach `s`. \
         Re-insert with `s[key] = value`, or bind without `&` to work on a copy at \
         b_ref_reshape_rekey_through_amp_link_on_a_nullable_receiver_is_error:1:155",
    );
}

/// B-Ref-Reshape (g5) — the REMOVAL leg through a keyed `&` view, which the same marker gates.
///
/// `s[30] = null` is `(Col-RemoveKeyed)`.  The cell is here because the rekey arm and the
/// removal arm read the marker from two different files, so a fix that restores one need not
/// restore the other — and every removal cell in this file uses a vector.
///
/// ⚠ The receiver here is a `sorted` on purpose, because a `sorted` is the ONLY keyed kind
/// that reaches this refusal.  `scopes.rs::reshaped_containers` collects a keyed removal just
/// when the container variable is `Type::Sorted`, and says why beside itself: `sorted` is the
/// INLINE keyed kind — its elements sit in key order in one dense array, so a removal shifts
/// every later POSITION exactly as a vector's does — while `hash` / `index` / `spatial` /
/// `trie` give each element its own record and leave every other key at the same address.
///
/// So the message ("a removal renumbers the remaining elements") is right here, and reading
/// `(Col-RemoveKeyed)` as contradicting it is a category error: that rule is about which KEYS
/// stay reachable, and a `&` view holds a POSITION.  Both hold at once.  Do not "fix" the
/// wording to a keyed one — loft#1458 was filed on exactly that misreading and closed invalid.
///
/// What the misreading did turn up is loft#1460, and it is NOT this cell: the deliberate
/// exclusion above was measured on a view of ANOTHER element (safe) and not on a view of the
/// REMOVED one, which corrupts a later insert that reuses the freed slot.
#[test]
fn b_ref_reshape_keyed_removal_under_amp_link_is_error() {
    code!(
        "struct Elm { key: integer, tag: integer } \
         fn test() { s: sorted<Elm[key]> = [Elm { key: 10, tag: 111 }, Elm { key: 30, tag: 333 }]; \
           c = &s[30]; s[30] = null; c.tag = 9; print(\"{len(s)}\\n\"); }"
    )
    .error(
        "cannot remove from `s` while `c` references a place inside it — a removal renumbers \
         the remaining elements, so a write through `c` would no longer reach the element it \
         names. Move it after the last use of `c`, or bind without `&` to work on a copy at \
         b_ref_reshape_keyed_removal_under_amp_link_is_error:1:1",
    );
}

/// B-Ref-Reshape (g) — writing a KEY field through a `&` reference into a keyed collection.
///
/// The third disturbance, and the odd one out: there is no liveness question (the key write IS
/// the use) and no "move it later" remedy, because the write itself is what destroys the place.
/// Changing a key would leave the element reachable by no key, so the write cannot reach the
/// collection — and a `&` may not be quietly turned into a copy, so it is refused.
#[test]
fn b_ref_reshape_rekey_through_amp_link_is_error() {
    code!(
        "struct Elm { key: integer, tag: integer } \
         fn test() { s: sorted<Elm[key]> = [Elm { key: 10, tag: 111 }, Elm { key: 30, tag: 333 }]; \
           c = &s[30]; c.key = 5; print(\"{s[5].tag}\\n\"); }"
    )
    .error(
        "cannot write the key field `key` through `c` — `key` is one of `s`'s keys, and changing \
         it would leave the element reachable by no key, so the write cannot reach `s`. \
         Re-insert with `s[key] = value`, or bind without `&` to work on a copy at \
         b_ref_reshape_rekey_through_amp_link_is_error:1:154",
    );
}

/// B-Ref-Reshape (h) — REPLACING the container while a `&` reference into it is live.
///
/// Nothing about the container's shape changed; the NAME stopped meaning the store, so the
/// reference points at a place that is no longer anybody's. Same verdict, different remedy
/// wording from the removal cause.
#[test]
fn b_ref_reshape_container_reassign_under_amp_link_is_error() {
    code!(
        "struct Box { n: integer } struct Mid { inner: Box } \
         fn test() { bx = Mid { inner: Box { n: 11 } }; c = &bx.inner; \
           bx = Mid { inner: Box { n: 22 } }; c.n = 99; print(\"{bx.inner.n}\\n\"); }"
    )
    .error(
        "cannot give `bx` a new value while `c` references a place inside it — `c` names a place \
         inside `bx`, and replacing `bx` leaves that place with nothing to point at. Move it \
         after the last use of `c`, or bind without `&` to work on a copy at \
         b_ref_reshape_container_reassign_under_amp_link_is_error:1:1",
    );
}

/// The POSITIVE cell for the re-key arm: a NON-key field written through the same `&` reference
/// is untouched. The trigger is the key, not the collection — widening it would take
/// write-through away from keyed elements generally.
#[test]
fn b_ref_reshape_non_key_field_through_amp_link_still_writes_through() {
    code!(
        "struct Elm { key: integer, tag: integer } \
         fn check() -> integer { \
           s: sorted<Elm[key]> = [Elm { key: 10, tag: 111 }, Elm { key: 30, tag: 333 }]; \
           c = &s[30]; c.tag = 99; s[30].tag ?? -1 }"
    )
    .expr("check()")
    .result(Value::Int(99));
}

/// The POSITIVE cell the refusal must not swallow: a link that is DEAD before the removal is
/// no conflict.  Liveness is the condition, not existence — the rustc rule.
#[test]
fn b_ref_reshape_dead_amp_link_before_removal_still_compiles() {
    code!(
        "struct Box { n: integer } \
         fn check() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           c = &v[0]; c.n = 99; v.remove(2); v[0].n }"
    )
    .expr("check()")
    .result(Value::Int(99));
}

/// The second POSITIVE cell: the callee removes, but from a DIFFERENT container than the one
/// the reference names.  Relating the two arguments is the whole precision of the check — a
/// rule keyed on "a callee that removes" alone would reject this.
#[test]
fn b_ref_reshape_reference_into_other_container_still_compiles() {
    code!(
        "struct Box { n: integer } \
         fn shift(target: &Box, all: &vector<Box>) { all.remove(0); target.n = 99; } \
         fn check() -> integer { v = [Box { n: 11 }, Box { n: 22 }]; \
           w = [Box { n: 44 }, Box { n: 55 }]; shift(w[1], v); w[1].n }"
    )
    .expr("check()")
    .advice(
        "`&` on parameter `target` only slows it down here — a `&`-reference is \
         double-indirect on every access, and field mutation already propagates to \
         the caller without it at b_ref_reshape_reference_into_other_container_still_compiles:1:70",
    )
    .result(Value::Int(99));
}

/// The third POSITIVE cell: the callee removes from a container it OWNS, so nothing the caller
/// holds is renumbered.  Guards the `RefVar` test in the call-graph closure — dropping it would
/// propagate a local's reshape up to every caller.
#[test]
fn b_ref_reshape_callee_local_removal_still_compiles() {
    code!(
        "struct Box { n: integer } \
         fn own(target: &Box) { mine = [Box { n: 44 }, Box { n: 55 }]; mine.remove(0); \
           target.n = 99 + mine[0].n; } \
         fn check() -> integer { v = [Box { n: 11 }, Box { n: 22 }]; own(v[1]); v[1].n }"
    )
    .expr("check()")
    .advice(
        "`&` on parameter `target` only slows it down here — a `&`-reference is \
         double-indirect on every access, and field mutation already propagates to \
         the caller without it at b_ref_reshape_callee_local_removal_still_compiles:1:49",
    )
    .result(Value::Int(154));
}

/// `@FR-B-Ref-Reshape` — the CALL-SITE half reads the callee's DISTURBANCE, whatever the
/// parameter's spelling (loft#1554 (1), a PLAIN vector container): the element follows across
/// the removal.
#[test]
fn b_ref_reshape_call_site_removal_through_a_plain_vector_follows_the_element() {
    code!(
        "struct Box { n: integer } \
         fn shift(target: Box, all: vector<Box>) { all.remove(0); target.n = 99; } \
         fn test() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           shift(v[2], v); v[1].n * 10 + len(v) }"
    )
    .result(Value::Int(992));
}

/// `@FR-B-Ref-Reshape` — the container is a FIELD of a struct parameter (loft#1554 (2)): the
/// element follows across the removal.
#[test]
fn b_ref_reshape_call_site_removal_from_a_field_follows_the_element() {
    code!(
        "struct Box { n: integer } struct Bag { items: vector<Box>, spare: vector<Box> } \
         fn shift(target: Box, bag: Bag) { bag.items.remove(0); target.n = 99; } \
         fn test() -> integer { b = Bag { items: [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }] }; \
           shift(b.items[2], b); b.items[1].n * 10 + len(b.items) }"
    )
    .result(Value::Int(992));
}

/// `@FR-B-Ref-Reshape` (@C193) — a GROWTH of a container that is a FIELD of a struct parameter:
/// the callee only appends, so the call takes its by-index form and the write lands
/// (`b.items[0]` becomes 99, three elements).
#[test]
fn b_ref_reshape_call_site_growth_of_a_field_follows_the_element() {
    code!(
        "struct Box { n: integer } struct Bag { items: vector<Box>, spare: vector<Box> } \
         fn stash(target: Box, bag: Bag) { bag.items += [Box { n: 44 }]; target.n = 99; } \
         fn test() -> integer { b = Bag { items: [Box { n: 11 }, Box { n: 22 }] }; \
           stash(b.items[0], b); b.items[0].n * 10 + len(b.items) }"
    )
    .result(Value::Int(993));
}

/// `@FR-B-Ref-Reshape` (@C193) — the same growth TWO frames down, through a plain vector
/// parameter: the callee and everything it calls only append, so the call takes its by-index
/// form and the write lands (`v[1]` becomes 99, three elements).
#[test]
fn b_ref_reshape_call_site_growth_two_frames_down_follows_the_element() {
    code!(
        "struct Box { n: integer } \
         fn more(all: vector<Box>) { all += [Box { n: 44 }]; } \
         fn stash(target: Box, all: vector<Box>) { more(all); target.n = 99; } \
         fn test() -> integer { v = [Box { n: 11 }, Box { n: 22 }]; \
           stash(v[1], v); v[1].n * 10 + len(v) }"
    )
    .result(Value::Int(993));
}

/// `@FR-B-Ref-Reshape` — the CALL CONTEXT: inside a format string the element argument stays
/// a NULLABLE read (`OpGetVectorNullable`), the second spelling of the projection (loft#1554
/// (5)).  The element follows across the removal, so the callee reads the record it was handed.
#[test]
fn b_ref_reshape_call_site_inside_a_format_string_follows_the_element() {
    code!(
        "struct Box { n: integer } \
         fn shift(target: Box, all: &vector<Box>) -> integer { all.remove(0); target.n } \
         fn test() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           r = \"{shift(v[2], v)}\"; (r as integer ?? 0) * 10 + len(v) }"
    )
    .result(Value::Int(332));
}

/// loft#1554 (6) — a `?`-DISCHARGED element argument is the same projection: its present arm
/// hands the callee the element.
#[test]
fn b_ref_reshape_call_site_discharged_element_is_error() {
    code!(
        "struct Box { n: integer } struct Bag { items: vector<Box>, spare: vector<Box> } \
         fn shift(target: Box, bag: Bag) { bag.items.remove(0); target.n = 99; } \
         fn test() { b = Bag { items: [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }] }; \
           shift(b.items[2]?, b); print(\"{b.items[1].n}\\n\"); }"
    )
    .error(
        "cannot pass both `b` and a reference into it to `shift` — `shift` removes from `bag`, \
         which renumbers the remaining elements while `target` still references one, so a write \
         through `target` would be lost. Pass the INDEX instead and read the element again \
         after the removal at b_ref_reshape_call_site_discharged_element_is_error:1:1",
    );
}

/// loft#1554 (7) — the element BOUND EARLIER to a plain local: the local's deps name only the
/// variable, so its own binding says which field it views.
#[test]
fn b_ref_reshape_call_site_element_bound_earlier_from_a_field_runs() {
    // `@FR-B-Ref-Reshape`: a plain LOCAL bind is exempt — it holds its copy (`(B-Copy)`, @C181),
    // so `t` names no element of `b`, the callee's write lands in that copy and the removal is
    // `b`'s alone (@C187 reads the copy rule's own copies).  A plain PARAMETER beside its
    // container stays refused (the tests around this one).
    code!(
        "struct Box { n: integer } struct Bag { items: vector<Box>, spare: vector<Box> } \
         fn shift(target: Box, bag: Bag) { bag.items.remove(0); target.n = 99; } \
         fn test() { b = Bag { items: [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }] }; \
           t = b.items[2]; shift(t, b); \
           assert(\"{b.items[0].n} {b.items[1].n} {len(b.items)} {t.n}\" == \"22 33 2 99\", \"copy\"); }"
    );
}

/// `@FR-B-Ref-Reshape` — the FIELD itself handed in as the container, beside an element of it
/// (loft#1554 (8)): the element follows across the callee's removal, so the write lands on
/// the record that moved to index 1.
#[test]
fn b_ref_reshape_call_site_field_passed_as_the_container_follows_the_element() {
    code!(
        "struct Box { n: integer } struct Bag { items: vector<Box>, spare: vector<Box> } \
         fn shift(target: Box, all: vector<Box>) { all.remove(0); target.n = 99; } \
         fn test() -> integer { b = Bag { items: [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }] }; \
           shift(b.items[2], b.items); b.items[1].n * 10 + len(b.items) }"
    )
    .result(Value::Int(992));
}

/// `@FR-B-Ref-Reshape` — a reference INTO an element (a struct field of it) is a place inside
/// the container as much as the element is (loft#1554 (9)): it follows the element across the
/// removal.
#[test]
fn b_ref_reshape_call_site_reference_into_an_element_follows_the_element() {
    code!(
        "struct In { k: integer } struct Out { inner: In, n: integer } \
         fn shift(target: In, all: vector<Out>) { all.remove(0); target.k = 99; } \
         fn test() -> integer { v = [Out { inner: In { k: 1 }, n: 11 }, Out { inner: In { k: 2 }, n: 22 }]; \
           shift(v[1].inner, v); v[0].inner.k * 10 + len(v) }"
    )
    .result(Value::Int(991));
}

/// loft#1554 (10) — a STRUCT-ENUM element aliases its record exactly as a struct does.
#[test]
fn b_ref_reshape_call_site_struct_enum_element_is_error() {
    code!(
        "enum Shape { Dot { r: integer }, Bar { w: integer, h: integer } } \
         fn shift(target: Shape, all: vector<Shape>) -> integer { all.remove(0); \
           match target { Dot { r } => r, Bar { w, h } => w + h } } \
         fn test() { v = [Dot { r: 1 }, Bar { w: 2, h: 3 }, Dot { r: 7 }]; \
           print(\"{shift(v[2], v)}\\n\"); }"
    )
    .error(
        "cannot pass both `v` and a reference into it to `shift` — `shift` removes from `all`, \
         which renumbers the remaining elements while `target` still references one, so a write \
         through `target` would be lost. Pass the INDEX instead and read the element again \
         after the removal at b_ref_reshape_call_site_struct_enum_element_is_error:1:1",
    );
}

/// loft#1554 — what the wider refusal must NOT take.  A callee growing a SIBLING field moves
/// nothing the element argument names: the call compiles and writes through.
#[test]
fn b_ref_reshape_call_site_growth_of_a_sibling_field_compiles() {
    code!(
        "struct Box { n: integer } struct Bag { items: vector<Box>, spare: vector<Box> } \
         fn stash(target: Box, bag: Bag) { bag.spare += [Box { n: 44 }]; target.n = 99; } \
         fn check() -> integer { b = Bag { items: [Box { n: 11 }, Box { n: 22 }] }; \
           stash(b.items[1], b); b.items[1].n + len(b.spare) }"
    )
    .expr("check()")
    .result(Value::Int(100));
}

/// `@FR-B-Ref-Reshape` — a local bound through a borrowing call on a SIBLING field (`d.code[0]!`)
/// does not alias a vector grown in another field (`d.variables`), even when the callee's body
/// walks elements of its parameter across nested calls (`selfhost/src/scope.loft:60`).
#[test]
fn b_ref_reshape_call_site_borrowed_call_on_sibling_field_compiles() {
    code!(
        "struct Block { operators: vector<Node> } \
         enum Node { NdNull, NdBlock { block: vector<Block> }, NdSet { inner: Node } } \
         struct Variable { name: text } \
         struct Function { name: text, variables: vector<Variable> } \
         struct Definition { code: vector<Node>, variables: Function } \
         struct Bundle { definitions: vector<Definition> } \
         fn number(x: Node) -> Node { x } \
         fn sweep_block(bl: Block, f: Function) -> Block { \
           f.variables += [Variable { name: \"tmp\" }]; \
           out: vector<Node> = []; \
           for op in bl.operators { out += [sweep_node(op, f)]; } \
           bl.operators = out; bl \
         } \
         fn sweep_node(n: Node, f: Function) -> Node { \
           match n { \
             NdBlock { block } => NdBlock { block: [sweep_block(block[0], f)] }, \
             NdSet { inner } => NdSet { inner: sweep_node(inner, f) }, \
             _ => n \
           } \
         } \
         fn check() -> integer { \
           b = Bundle { definitions: [Definition { \
             code: [NdBlock { block: [Block { operators: [NdNull] }] }], \
             variables: Function { name: \"g\", variables: [] } \
           }] }; \
           for d in b.definitions { \
             code = number(d.code[0]!); \
             code = sweep_node(code, d.variables); \
             if !(code is NdBlock) { return 0; } \
           } \
           len(b.definitions[0].variables.variables) \
         }"
    )
    .expr("check()")
    .result(Value::Int(1));
}

/// loft#1554 — …nor a callee that disturbs a DIFFERENT container parameter than the one the
/// element lives in…
#[test]
fn b_ref_reshape_call_site_another_parameter_disturbed_compiles() {
    code!(
        "struct Box { n: integer } \
         fn stash(target: Box, a: vector<Box>, b: vector<Box>) { b += [Box { n: 5 }]; \
           target.n = 90 + len(a); } \
         fn check() -> integer { v = [Box { n: 11 }, Box { n: 22 }]; w = [Box { n: 1 }]; \
           stash(v[0], v, w); v[0].n + len(w) }"
    )
    .expr("check()")
    .result(Value::Int(94));
}

/// loft#1554 — …nor a SCALAR read out of an element, which copies and names no place…
#[test]
fn b_ref_reshape_call_site_scalar_of_an_element_compiles() {
    code!(
        "struct Box { n: integer } \
         fn shift(n: integer, all: vector<Box>) -> integer { all.remove(0); n } \
         fn check() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           shift(v[2].n, v) + len(v) }"
    )
    .expr("check()")
    .result(Value::Int(35));
}

/// loft#1554 — …nor an element of ANOTHER container, whatever the callee does to this one.
#[test]
fn b_ref_reshape_call_site_element_of_another_container_compiles() {
    code!(
        "struct Box { n: integer } \
         fn shift(target: Box, all: vector<Box>) { all.remove(0); target.n = 99; } \
         fn check() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           w = [Box { n: 1 }]; shift(w[0], v); w[0].n + v[0].n + len(v) }"
    )
    .expr("check()")
    .result(Value::Int(123));
}

/// The POSITIVE cell the refusal must not swallow: a link that is DEAD before the removal is
/// no conflict.  Liveness is the condition, not existence — the rustc rule.
///
/// FIXED (F9 step 1).  It was a REGRESSION @PLN130 F2 introduced on this branch rather than a
/// pre-existing gap: the installed mainline binary (which has no materialise) answers 99, and
/// F2 answered 11.  F2's reshape path keyed on the CONTAINER and was order-blind, so it
/// materialised any view of a container reshaped ANYWHERE in the function — even one dead long
/// before the removal.  Two things followed, both on @PLN130's own closure bar: a write that
/// used to land was LOST, and the advice claimed "`v` is modified while `c` is in use" when
/// `c` was not in use at all.
///
/// `collect_views_to_materialise` now walks both causes in source order and condemns a view
/// only where it is USED after the disturbance.  The boundary is
/// `probes/39-f2-liveness-boundary.loft`; the CI form is
/// `tests/scripts/148-view-liveness-across-reshape.loft`.  The view is a `&` link: a plain
/// `c = v[0]` is a copy (`@FR-B-Copy`), so its write never reaches `v` whatever the removal.
#[test]
fn f2_dead_view_before_removal_keeps_writing_through() {
    code!(
        "struct Box { n: integer } \
         fn check() -> integer { v = [Box { n: 11 }, Box { n: 22 }, Box { n: 33 }]; \
           c = &v[0]; c.n = 99; v.remove(2); v[0].n }"
    )
    .expr("check()")
    .result(Value::Int(99));
}

/// loft#874 — a key field the ELEMENT type does not have used to be an ICE.
///
/// `Data::attr` answers `usize::MAX` for a name it cannot find and `set_mutable`
/// handed that straight to `attributes[…]`, so an ordinary typo panicked with a Rust
/// source location and a caret on a line that was correct as written. The way in that
/// was reported is the `hash<K, V>` spelling every other language uses, but a plain
/// misspelling reaches it too — the same defect, and the far more likely one.
#[test]
fn keyed_collection_unknown_key_field_is_a_diagnostic_not_an_ice() {
    code!("struct At { ca_key: integer, ca_at: integer }\nstruct W { idx: hash<At[ca_kye]> }")
        .error(
            "Field `idx`: `ca_kye` is not a field of `At`, so it cannot be a key — did you \
             mean `ca_key`? A keyed collection names its keys as FIELDS OF ITS ELEMENT — \
             write `hash<Element[key_field]>`, not `hash<key, Element>` at \
             keyed_collection_unknown_key_field_is_a_diagnostic_not_an_ice:2:11",
        );
}

/// The same guard for a name too far off to suggest: the message lists what IS
/// available rather than going quiet, because the user's model of the syntax is what
/// is wrong and a bare "unknown field" would leave it intact.
#[test]
fn keyed_collection_unknown_key_field_lists_the_fields_when_it_cannot_suggest() {
    code!("struct At { ca_key: integer, ca_at: integer }\nstruct W { idx: sorted<At[zzzzzz]> }")
        .error(
            "Field `idx`: `zzzzzz` is not a field of `At`, so it cannot be a key — the fields \
             of `At` are: ca_key, ca_at. A keyed collection names its keys as FIELDS OF ITS \
             ELEMENT — write `hash<Element[key_field]>`, not `hash<key, Element>` at \
             keyed_collection_unknown_key_field_lists_the_fields_when_it_cannot_suggest:2:11",
        );
}

/// loft#923 — a KEYED collection cannot be a vector ELEMENT, and the refusal
/// lands where it is declared.
///
/// Every route to using one failed. A literal element types as the CONTENT
/// struct, so `vh += [[E{…}]]` was a type error; appending a keyed LOCAL walked
/// off the type table; and `--native` never got that far, because the element
/// type was never created and the generated `init()` named a binding no line
/// made (rustc E0425). So the type could be declared, and only declared — which
/// is why it is refused rather than given storage, the same call
/// DESIGN_DECISIONS C113 makes for two `index` members over one key.
///
/// The message names the KIND (`a `hash` cannot be…`) rather than the full type.
/// The keys are not what is wrong here — no keyed collection of any shape has an
/// element form — so naming them would only add width to a refusal that applies
/// whatever they are.
///
/// It used to have a second reason: `Type::name` rendered a keyed type's key list
/// in the schema's debug spelling (`sorted<E,[("k", true)]>`) rather than the
/// source's (`sorted<E[k]>`). loft#956 fixed that by adding `Type::source_name`
/// beside `name` rather than re-spelling `name` itself, which is right — `name` is
/// the SCHEMA KEY, and re-spelling it re-identifies the type.
///
/// Splitting them into two match statements is what kept drifting, and never at a
/// keyed arm: `source_name`'s catch-all assumed everything it did not list "already
/// reads as the source writes it", which is true of a leaf and false of a
/// CONSTRUCTOR, whose inner it rendered through `name`. Each pass added the
/// constructor someone had a symptom for — `Optional` and `&` in loft#1434, so
/// `hash<It[k]>?` read right while `fn(&hash<It[k]>)` did not.
///
/// loft#1449 closed the shape rather than the next instance: `name` and
/// `source_name` are two flags on ONE body, the recursion carries the flag, and a
/// leaf reads the same under both — so a constructor cannot be forgotten. What a
/// diagnostic asks for is gated by `scripts/diagnostic_spelling.py`.
/// `a_nullable_keyed_collection_is_refused_in_the_source_spelling` below is the
/// wrapper cell.
#[test]
fn keyed_collection_as_a_vector_element_is_refused() {
    code!("struct Ent { k: integer, v: integer }\nfn test() { vh: vector<hash<Ent[k]>> = []; }")
        .error(
            "a `hash` cannot be a vector ELEMENT — a keyed collection has no element form \
             anything can write, so `vector<hash<…>>` could only ever be declared and stay \
             empty. Hold it in a struct and make a vector of THAT: the extra record is what \
             the element would have been anyway. at \
             keyed_collection_as_a_vector_element_is_refused:2:39",
        );
}

/// loft#1434 / loft#1445 — a diagnostic names a keyed type as the SOURCE writes it, through a
/// wrapper.
///
/// `Type::source_name` carried arms for the keyed collections and none for `Optional`,
/// `RefVar` or `Rewritten`, so those fell to `_ => self.name(data)` — and `name`, the schema
/// KEY, re-spells the payload they wrap.  The debug spelling leaked through the single
/// character the author added: `&hash<Row[id]>` reached the reader as `&hash<Row,["id"]>`.
///
/// This cell is the `RefVar` arm; the `Optional` arm is
/// `tests/scripts/1434-a-diagnostic-spells-a-keyed-type-as-the-source-does.loft`.  They are
/// separate match arms and are scored separately.
///
/// The message itself is NOT what this pins — only how it spells the type.  It used to be
/// loft#1445's refusal (a `&hash` parameter cannot take `+=`); that refusal is LIFTED, since
/// `c += [Row{…}]` through a `&` link is the whole point of loft#1445's rework, so the cell
/// moved to the next thing that names a `&`-wrapped keyed type — a whole-value assignment of
/// the wrong type to the same parameter, which reaches the identical renderer.  Moving it
/// rather than deleting it is what the previous note asked for: the `RefVar` arm has no other
/// guard, and a lifted refusal must not take the spelling guard with it.
#[test]
fn a_reference_to_a_keyed_collection_is_named_as_written() {
    code!(
        "struct Row { id: integer, tag: text }\n\
         fn one(c: &hash<Row[id]>) { v: vector<Row> = []; c = v; }"
    )
    .error(
        "Variable 'c' cannot change type from &hash<Row[id]> to vector<Row>; use a new \
         variable name or cast with 'as' at \
         a_reference_to_a_keyed_collection_is_named_as_written:2:56",
    );
}

/// loft#1275 — a NAMED method required at two arities by one bound set, which stays refused
/// after the stub key gained the arity.
///
/// The key carries the arity now, so two signatures of one name are two stubs and an OPERATOR
/// reaches both: `-` is unary or binary by its SYNTAX, so `call_op` asks for the exact one.
/// A method call cannot: it resolves its RECEIVER before its arguments are parsed, so
/// `x.sizer()` has no arity to ask with. Refusing at the declaration names both arities and
/// the cure; letting it through would resolve one of them by accident.
/// loft#1434 — the refusal names the `?` and the discharge, and spells the keyed type
/// the way the author wrote it.
///
/// Both halves matter and they fail independently: a message that renders
/// `hash<Ent,["k"]>?` is telling an author about a type they did not write, and one that
/// only lists the iterable kinds never says the `?` is the problem. The keys carry their
/// DIRECTION too — `sorted<E[-k]>` — which the debug spelling rendered as `("k", false)`.
#[test]
fn a_nullable_keyed_collection_is_refused_in_the_source_spelling() {
    code!(
        "struct Ent { k: integer, v: integer }\nfn test() { h: hash<Ent[k]>? = []; for e in h { } }"
    )
    .error(
        "cannot iterate over hash<Ent[k]>? because it is NULLABLE — a `hash<Ent[k]>` is \
             iterable, but there is no implicit unwrap.  Discharge it first: add `?` (the \
             type's default, an empty collection) or `?? []`; either spelling gives an absent \
             collection zero iterations at \
             a_nullable_keyed_collection_is_refused_in_the_source_spelling:2:48",
    );
    // The refusal stands alone: the `for` now consumes its body and answers an empty block
    // when its source is refused, so the cascade this test once had to assert — "Expect
    // token ;" at the same position — is gone (loft#1453's second half).
}

/// loft#1449 — a keyed collection nested inside a FUNCTION type is spelled as its author
/// wrote it too.
///
/// This is the cell the wrapper fix above could not reach.  `source_name` grew an arm per
/// wrapper someone had a symptom for — `Optional` and `&` — while every other CONSTRUCTOR
/// still fell to a catch-all that rendered its inner through `name`, the schema key.  So a
/// `hash<Ent[k]>?` read correctly and a `fn(&hash<Ent[k]>)` did not, in the same build.
///
/// The two spellings are one body now, and its recursion carries which job it is doing, so
/// what this pins is not the function arm in particular: it is that a type is spelled ONE
/// way all the way down.  A rendering added for a new constructor is covered by construction.
#[test]
fn a_keyed_collection_inside_a_function_type_keeps_the_source_spelling() {
    code!(
        "struct Ent { k: integer, v: integer }\nfn keyed(x: &hash<Ent[k]>) -> integer { 1 }\nfn test() { b: integer = keyed; }"
    )
    .error(
        "Variable 'b' cannot change type from integer to fn(&hash<Ent[k]>) -> integer; \
         use a new variable name or cast with 'as' at \
         a_keyed_collection_inside_a_function_type_keeps_the_source_spelling:3:32",
    );
}

#[test]
fn one_bound_set_cannot_require_two_signatures_of_one_method() {
    code!(
        "interface HasSize1 { fn sizer(self: Self) -> integer }\n\
         interface HasSize2 { fn sizer(self: Self, scale: integer) -> integer }\n\
         struct A1301 { v: integer }\n\
         fn sizer(self: A1301) -> integer { self.v }\n\
         fn one<T: HasSize1 + HasSize2>(x: T) -> integer { x.sizer() }\n\
         fn test() { }"
    )
    .error(
        "the bounds on 'T' require two different 'sizer' — one taking 1 parameter(s) and one \
         taking 2 — and a method call resolves its receiver before its arguments, so only one \
         of them can be reached. Bound 'T' by the interface that declares the one this body \
         calls, and give the other its own generic at \
         one_bound_set_cannot_require_two_signatures_of_one_method:5:40",
    );
}

/// loft#1275's own reproducer, and the case that CLOSED `formal/interfaces.md` `D-gen-4`.
///
/// `(G-Iface)` calls an interface a set of SIGNATURES, so declaring `-` at both arities asks
/// for two requirements and not one. `-` desugars to `OpMin` either way, and while the stub
/// key spelled only the NAME the second declaration was silently dropped — the interface
/// carried one `OpMin`, and `a - b` under any bound was refused with *"operator 'Min' requires
/// a concrete type"*. The key carries the arity now, so both are reachable and this compiles
/// and runs.
#[test]
fn one_interface_may_declare_both_arities_of_minus() {
    code!(
        "interface SubNeg { operator minus(self: Self, other: Self) -> Self\n\
         operator negate(self: Self) -> Self }\n\
         fn both<T: SubNeg>(a: T, b: T) -> T { -(a - b) }"
    )
    .expr("both(10, 3)")
    .result(Value::Int(-7));
}

/// loft#1301 / loft#1300 — two generic headers that both write `T` bind two DIFFERENT
/// variables, and each is judged against its own bounds.
///
/// `formal/interfaces.md` `(G-Gen)` says a header *introduces* its type variable, so the
/// binding is per-header. The implementation gave the spelling file scope: one placeholder
/// stood for every `T`, and the bound-method stubs hang off that placeholder. A stub carries a
/// SIGNATURE, so whichever header was declared first owned it and the second's calls were
/// checked against a parameter list its author never wrote — order-dependently. Renaming one
/// variable to `U` cured it, which is what named the axis.
///
/// The pair below is the reported reproducer; the full matrix — the two arities of `-`, a
/// same-arity different-parameter-type pair, a same-parameters different-return pair, and the
/// sharing that must survive — is
/// `tests/scripts/1300-a-generic-header-binds-its-own-type-variable.loft`.
#[test]
fn two_headers_writing_the_same_type_variable_are_two_variables() {
    code!(
        "interface HasSize1 { fn sizer(self: Self) -> integer }\n\
         interface HasSize2 { fn sizer(self: Self, scale: integer) -> integer }\n\
         struct A1301 { v: integer }\n\
         struct B1301 { v: integer }\n\
         fn sizer(self: A1301) -> integer { self.v }\n\
         fn sizer(self: B1301, scale: integer) -> integer { self.v * scale }\n\
         fn one<T: HasSize1>(x: T) -> integer { x.sizer() }\n\
         fn two<T: HasSize2>(x: T) -> integer { x.sizer(10) }\n\
         fn test() -> integer { return one(A1301 { v: 7 }) + two(B1301 { v: 7 }); }"
    )
    .result(Value::Int(77));
    // The declaration ORDER was what decided which header owned the stub, so the swap is the
    // cell that says the cure is not order-sensitive either.
    code!(
        "interface HasSize1 { fn sizer(self: Self) -> integer }\n\
         interface HasSize2 { fn sizer(self: Self, scale: integer) -> integer }\n\
         struct A1301 { v: integer }\n\
         struct B1301 { v: integer }\n\
         fn sizer(self: A1301) -> integer { self.v }\n\
         fn sizer(self: B1301, scale: integer) -> integer { self.v * scale }\n\
         fn two<T: HasSize2>(x: T) -> integer { x.sizer(10) }\n\
         fn one<T: HasSize1>(x: T) -> integer { x.sizer() }\n\
         fn test() -> integer { return one(A1301 { v: 7 }) + two(B1301 { v: 7 }); }"
    )
    .result(Value::Int(77));
}

/// The CONTROLS, and they are what two earlier attempts at this diagnostic failed.
///
/// Sharing a stub is the NORM: same interface twice, or two interfaces declaring the same
/// method the SAME way, legitimately share one placeholder and one stub. A predicate that
/// compared the STUB against an interface method rather than child-to-child reported a
/// conflict on `default/01_code.loft` itself — `assert_eq` and `assert_ne` share
/// `AssertValue: Equatable + Printable` — and refused every program. Different method NAMES
/// never collide at all.
///
/// The third cell below was the WORKAROUND while two headers writing `T` shared a stub; it
/// now answers the same as writing `T` twice, and stays as the control that says a renamed
/// variable did not become a second class of thing.
#[test]
fn legitimate_stub_sharing_is_not_a_conflict() {
    // Same method name, same signature, two generics both using `T`.
    code!(
        "interface Q1 { fn gamma(self: Self) -> integer }\n\
         interface Q2 { fn gamma(self: Self) -> integer }\n\
         struct B1301 { v: integer }\n\
         fn gamma(self: B1301) -> integer { self.v }\n\
         fn one<T: Q1>(x: T) -> integer { x.gamma() }\n\
         fn two<T: Q2>(x: T) -> integer { x.gamma() + 1 }\n\
         fn test() -> integer { return one(B1301 { v: 7 }) + two(B1301 { v: 7 }); }"
    )
    .result(Value::Int(15));
    // Different method names, two generics both using `T`.
    code!(
        "interface P1 { fn alpha(self: Self) -> integer }\n\
         interface P2 { fn beta(self: Self, n: integer) -> integer }\n\
         struct C1301 { v: integer }\n\
         fn alpha(self: C1301) -> integer { self.v }\n\
         fn beta(self: C1301, n: integer) -> integer { self.v * n }\n\
         fn one<T: P1>(x: T) -> integer { x.alpha() }\n\
         fn two<T: P2>(x: T) -> integer { x.beta(10) }\n\
         fn test() -> integer { return one(C1301 { v: 7 }) + two(C1301 { v: 7 }); }"
    )
    .result(Value::Int(77));
    // And the cure the message names actually works.
    code!(
        "interface R1 { fn delta(self: Self) -> integer }\n\
         interface R2 { fn delta(self: Self, n: integer) -> integer }\n\
         struct D1301 { v: integer }\n\
         fn delta(self: D1301) -> integer { self.v }\n\
         fn one<T: R1>(x: T) -> integer { x.delta() }\n\
         fn two<U: R2>(x: U) -> integer { x.delta(1) }\n\
         fn test() -> integer { return one(D1301 { v: 7 }); }"
    )
    .result(Value::Int(7));
}

/// loft#1298 — the same refusal for the spelling that writes NO type.
///
/// The declaration check above was described as *"the one chokepoint every `vector<…>`
/// element passes through"*, and it is not: an INFERRED literal never writes the type, so
/// `hs = [mk(1), mk(2)]` where `mk` returns a `hash<E[k]>` reached no check at all. It
/// panicked the interpreter instead — the element copy landed on `u16::MAX`, which the
/// source-free bit masks to `0x7FFF`, an index into an 85-row type table.
///
/// Refused rather than made to work, and that was MEASURED rather than assumed: giving the
/// element the collection's own registered row gets past the type table and then corrupts
/// the block chain (*"block chain is malformed … a block owning no words"*, then a divide by
/// zero), so the storage has no room for a keyed element either. The message's own cure —
/// hold it in a struct — is verified to work.
#[test]
fn an_inferred_keyed_vector_element_is_refused_too() {
    code!(
        "struct Ent { k: integer, v: integer }\n\
         fn mk() -> hash<Ent[k]> { h: hash<Ent[k]> = []; h }\n\
         fn test() { hs = [mk(), mk()]; }"
    )
    .error(
        "a `hash` cannot be a vector ELEMENT — a keyed collection has no element form \
         anything can write, so `vector<hash<…>>` could only ever be declared and stay \
         empty. Hold it in a struct and make a vector of THAT: the extra record is what \
         the element would have been anyway. at \
         an_inferred_keyed_vector_element_is_refused_too:3:30",
    );
}

/// The CONTROL for the refusal above: a keyed literal built THROUGH a keyed destination is
/// a different construct (its elements are the CONTENT struct, not collections) and must
/// still build, as must a nested VECTOR literal beside it. A refusal that fired on either
/// would satisfy the test above and take a working spelling with it.
#[test]
fn a_keyed_destination_literal_and_a_nested_vector_still_build() {
    code!(
        "struct Ent { k: integer, v: integer }\n\
         fn test() -> integer { h: hash<Ent[k]> = [Ent { k: 1, v: 7 }, Ent { k: 2, v: 8 }]; \
         vv = [[1, 2], [3, 4]]; return len(h) + len(vv); }"
    )
    .result(Value::Int(4));
}

/// Every keyed kind, not just the one that was reported: `spatial` and `trie`
/// reach the same dead end, and a rule that names three of five kinds is how
/// loft#922's field-replace path left two of them broken.
/// @C114 — a keyed collection is refused as a vector element.
#[test]
fn every_keyed_kind_is_refused_as_a_vector_element() {
    code!("struct Ent { k: integer, v: integer }\nfn test() { vh: vector<sorted<Ent[k]>> = []; }")
        .error(
            "a `sorted` cannot be a vector ELEMENT — a keyed collection has no element form \
             anything can write, so `vector<sorted<…>>` could only ever be declared and stay \
             empty. Hold it in a struct and make a vector of THAT: the extra record is what \
             the element would have been anyway. at \
             every_keyed_kind_is_refused_as_a_vector_element:2:41",
        );
    code!("struct Ent { k: integer, v: integer }\nfn test() { vh: vector<index<Ent[k]>> = []; }")
        .error(
            "a `index` cannot be a vector ELEMENT — a keyed collection has no element form \
             anything can write, so `vector<index<…>>` could only ever be declared and stay \
             empty. Hold it in a struct and make a vector of THAT: the extra record is what \
             the element would have been anyway. at \
             every_keyed_kind_is_refused_as_a_vector_element:2:40",
        );
    code!(
        "struct Pt { x: integer, y: integer }\nfn test() { vh: vector<spatial<Pt[x, y]>> = []; }"
    )
    .error(
        "a `spatial` cannot be a vector ELEMENT — a keyed collection has no element form \
             anything can write, so `vector<spatial<…>>` could only ever be declared and stay \
             empty. Hold it in a struct and make a vector of THAT: the extra record is what \
             the element would have been anyway. at \
             every_keyed_kind_is_refused_as_a_vector_element:2:44",
    );
    code!("struct Wd { nm: text, v: integer }\nfn test() { vh: vector<trie<Wd[nm]>> = []; }")
        .error(
            "a `trie` cannot be a vector ELEMENT — a keyed collection has no element form \
             anything can write, so `vector<trie<…>>` could only ever be declared and stay \
             empty. Hold it in a struct and make a vector of THAT: the extra record is what \
             the element would have been anyway. at \
             every_keyed_kind_is_refused_as_a_vector_element:2:39",
        );
}

/// loft#1266's sibling from the Safety-chapter review — the enum variant limit.
///
/// A plain enum is one byte and both ends of it are reserved: `0` is the undefined value
/// the variants are numbered away from, and `255` is the null sentinel every scalar type
/// has (`OpConvBoolFromEnum` is `@v1 != 255 && @v1 != 0`).  So 254 variants is the whole
/// domain, and the guard used to fire one variant too late in a way that had no upper
/// bound on the damage: 255 variants COMPILED and the last one answered `null` while
/// `match` sent it to the wildcard; 256 variants overflowed the `u8` — an internal
/// compiler error under debug assertions, a wrap to the reserved `0` without them, and the
/// ICE named a position inside `default/05_coroutine.loft` rather than the enum.
///
/// The reading half — that 254 variants still WORK and the last one is an ordinary value —
/// is `tests/scripts/the-reference-safety-traps-are-what-it-catalogues.loft`, which cannot
/// hold this cell because the fixed compiler refuses to parse it.
#[test]
fn enum_variant_limit_refuses_the_255th() {
    let variants: Vec<String> = (0..255).map(|i| format!("  V{i},")).collect();
    let src = format!("enum Wide {{\n{}\n}}\n", variants.join("\n"));
    code!(&src).error(
        "Too many enum variants — an enum holds at most 254, because a variant is one byte \
         and 0 and 255 are reserved at enum_variant_limit_refuses_the_255th:256:3",
    );
}

// ── generic bounds refuse exactly what they do not guarantee (Generics-chapter review) ──
//
// The reference's table of built-in interfaces was a copy of INTERFACES.md's DESIGN rather
// than of `default/01_code.loft`, so it promised `-` under `Addable` and all four operators
// under `Numeric`.  The permitted half is
// `tests/scripts/the-reference-bounds-permit-what-it-lists.loft`; these are the refusals,
// as Rust tests rather than `@EXPECT_ERROR` cells so that every one is matched instead of
// only the first (loft#1261).

/// `Addable` is `+` alone — its declaration carries one method and `-` is not it.
#[test]
fn generic_bound_addable_refuses_subtraction() {
    code!("fn probe<T: Addable>(a: T, b: T) -> T { a - b }\nfn test() { }").error(
        "generic type T: operator '-' needs the bound `Subtractable`; add it to the bounds of T at \
         generic_bound_addable_refuses_subtraction:1:47",
    );
}

/// `Numeric` is `*` and the unary `-`; `+` belongs to `Addable` and is refused here.
#[test]
fn generic_bound_numeric_refuses_addition() {
    code!("fn probe<T: Numeric>(a: T, b: T) -> T { a + b }\nfn test() { }").error(
        "generic type T: operator '+' needs the bound `Addable`; add it to the bounds of T at \
         generic_bound_numeric_refuses_addition:1:47",
    );
}

/// …and division, which no bound offers at all.
#[test]
fn generic_bound_numeric_refuses_division() {
    code!("fn probe<T: Numeric>(a: T, b: T) -> T { a / b }\nfn test() { }").error(
        "generic type T: operator '/' requires a concrete type at \
         generic_bound_numeric_refuses_division:1:47",
    );
}

/// An UNBOUNDED T carries no comparison either — the chapter's "you can only assign and
/// return T" is about `==` as much as about arithmetic.
#[test]
fn an_unbounded_generic_refuses_equality() {
    code!("fn probe<T>(a: T, b: T) -> boolean { a == b }\nfn test() { }").error(
        "generic type T: operator '==' needs the bound `Equatable`; add it to the bounds of T at \
         an_unbounded_generic_refuses_equality:1:45",
    );
}

/// A field read needs a concrete type: the bound says which OPERATIONS exist, never which
/// fields.
#[test]
fn a_generic_refuses_field_access() {
    code!("struct P { f: integer }\nfn probe<T>(a: T) -> integer { a.f }\nfn test() { }").error(
        "generic type T: field access requires a concrete type at \
         a_generic_refuses_field_access:2:37",
    );
}

/// `D-Every-Var` (@PLN165 C1): every type variable has to be named by SOME parameter, because
/// the call infers it from its arguments.  The first parameter is not special — the binding
/// reads every one — so a variable in a later parameter compiles.
#[test]
fn a_type_variable_must_reach_a_parameter() {
    code!("fn probe<T>(n: integer) -> integer { n }\nfn test() { }").error(
        "type variable T of `probe` appears in no parameter — a call infers a type variable from \
         its arguments, so each must name one (`fn probe<T>(x: T, …)`) at \
         a_type_variable_must_reach_a_parameter:1:27",
    );
}

#[test]
fn a_type_variable_in_a_later_parameter_binds() {
    code!(
        "fn probe<T: Printable>(tag: text, x: T) -> text { \"{tag}{x}\" }\nfn test() { assert(probe(\"t\", 4) == \"t4\", \"\"); }"
    );
}

/// A user type that has not defined the bound's operator is refused at the CALL, which is
/// where the concrete type is known — and the message names the function to write.
#[test]
fn a_user_type_missing_the_operator_is_refused_at_the_call() {
    code!(
        "struct Pri { value: integer }\n\
         fn biggest<T: Ordered>(a: T, b: T) -> T { if a > b { a } else { b } }\n\
         fn test() { r = biggest(Pri{value: 3}, Pri{value: 7}); }"
    )
    .error(
        "'Pri' does not satisfy interface 'Ordered': missing `operator compare(self: Pri, other: Pri) -> Ordering` at \
         a_user_type_missing_the_operator_is_refused_at_the_call:3:54",
    )
    .warning(
        "Variable r is never read at a_user_type_missing_the_operator_is_refused_at_the_call:3:16",
    );
}
/// A bound is satisfied by a SIGNATURE, not by a name (loft#1274).
///
/// `formal/interfaces.md` (G-Sat) says a type satisfies an interface when a function with the
/// interface's signature is visible — and `Numeric` declares `operator negate(self: Self) -> Self`, the
/// UNARY negation. A binary `a - b` in a `<T: Numeric>` body desugars to the same `OpMin`, so
/// a name-only test said the bound covered it: the call bound one operand too many, dropped
/// `b`, and computed `-a` on both backends with no diagnostic. The float case answered an
/// integer, so the result type was wrong too.
///
/// It now takes the refusal `Addable` already gave the same expression. No built-in bound
/// offers binary subtraction; whether one SHOULD is a separate question about letting the two
/// arities of `OpMin` coexist in one interface.
///
/// The reading half — that the operators the bound DOES declare still work, and that the
/// `!=` / `<=` / `>=` derivations are untouched — is
/// `tests/scripts/1274-a-bound-is-satisfied-by-signature-not-name.loft`, which cannot hold
/// this cell because the fixed compiler refuses to parse it.
#[test]
fn binary_minus_under_numeric_is_refused_not_bound_to_the_unary_op() {
    code!("fn gsub<T: Numeric>(a: T, b: T) -> T { a - b }\nfn run() -> integer { gsub(9, 4) }")
        .error(
            "generic type T: operator '-' needs the bound `Subtractable`; add it to the bounds of T at \
             binary_minus_under_numeric_is_refused_not_bound_to_the_unary_op:1:46",
        );
}

/// A closure may not replace the whole value of a captured heap PARAMETER (loft#1281).
///
/// A parameter is never the target of `=` (`(F-ParamNoAssign)`), and the capture has no route
/// back to the parameter's SLOT, so before the refusal the write went to the store the closure
/// record's DbRef copy names — which `(F-ParamHeap)` makes the CALLER's. `fn f(p:
/// vector<integer>) { g = fn() { p = [7,7]; }; g(); }` left the caller's `[1,2]` as `[7,7]`
/// on both backends with nothing reported.
///
/// Refusing is the call the `&`-scalar shape takes one rule over (DESIGN_DECISIONS C115
/// carries both halves): making it
/// mean what it says needs the binding reachable from the closure plus a write-back, which
/// the cell machinery cannot supply for a heap value.
///
/// The shapes it must NOT reach — a mutation through the capture, a captured LOCAL, a
/// captured scalar parameter, a `&` parameter — are
/// `tests/scripts/1281-a-closure-cannot-replace-a-captured-parameter.loft`, which cannot
/// hold these cells because the fixed compiler refuses to parse them.
/// @C115 — nor rebind a captured heap parameter.
#[test]
fn a_closure_cannot_replace_a_captured_heap_parameter() {
    // The cure the message names is the whole of the diagnostic's value, so it is matched in
    // full rather than by a prefix: a reader who is told only "you cannot" rewrites the
    // wrong half.
    let msg = |col: &str| {
        format!(
            "Cannot replace the whole value of the captured parameter 'p' from a closure — \
             the closure shares the caller's storage, so the replacement would reach the \
             caller, where a rebind of a parameter is local to this function. Change it in \
             place if the caller should see it (`p.clear()`, `p += [...]`, `p[i] = ...`), or \
             build a local and use that. at \
             a_closure_cannot_replace_a_captured_heap_parameter:{col}"
        )
    };
    // every right-hand side, since the defect was in the destination and not the source
    code!("fn f(p: vector<integer>) { g = fn() { p = [7, 7]; }; g(); }\nfn run() -> integer { 1 }")
        .error(&msg("1:27"));
    code!(
        "fn mk() -> vector<integer> { v: vector<integer> = []; v += [7]; v }\n\
         fn f(p: vector<integer>) { g = fn() { p = mk(); }; g(); }\nfn run() -> integer { 1 }"
    )
    .error(&msg("2:27"));
    code!(
        "fn f(p: vector<integer>) { o: vector<integer> = []; o += [7]; \
         g = fn() { p = o; }; g(); }\nfn run() -> integer { 1 }"
    )
    .error(&msg("1:27"));
    // and every heap KIND, since the leak was not vector-specific
    code!(
        "struct R { k: integer, v: integer }\n\
         fn mkh() -> hash<R[k]> { h: hash<R[k]> = []; h += [R { k: 9, v: 9 }]; h }\n\
         fn f(p: hash<R[k]>) { g = fn() { p = mkh(); }; g(); }\nfn run() -> integer { 1 }"
    )
    .error(&msg("3:22"));
    code!(
        "struct S { n: integer }\n\
         fn f(p: S) { g = fn() { p = S { n: 9 }; }; g(); }\nfn run() -> integer { 1 }"
    )
    .error(&msg("2:13"));
}

/// B-Ref-Reshape (g6) — a TEXT key, which never reached the guard at all.
///
/// The key-write question used to be asked inside ONE lowering route: the `OpGet<T>` ->
/// `OpSet<T>` seam in `call_to_set_op`, whose own comment said *"every `c.field = …` on a
/// SCALAR field arrives here"*.  That word was the hole.  `assign_text` builds `OpSetText`
/// directly and never arrives, so a `text` KEY was never asked about — and `trie` keys on
/// exactly one `text` field, so it was the kind that could only ever be hit.
///
/// What it cost, silently, on both backends: `c = &h["aa"]; c.name = "zz"` on a
/// `hash<Nm[name]>` left the record reachable by NO key (`h["aa"]` and `h["zz"]` both miss)
/// while `len(h)` still answered 1.  On a `sorted` the record was still findable but the
/// tree order it is searched by was not re-established.  Two kinds, two different wrong
/// answers, no diagnostic either way.
///
/// The question now lives once in `parse_assign_op_inner`, beside the const guard, which
/// that function already documents as the reason: *"a guard held inside a route is only as
/// complete as that route's target-shape test and every shape it declines falls through
/// unchecked.  Two did."*  A third did.
#[test]
fn b_ref_reshape_rekey_a_text_key_through_amp_link_is_error() {
    code!(
        "struct Nm { name: text, v: integer } \
         fn test() { h: hash<Nm[name]> = [Nm { name: \"aa\", v: 1 }]; \
           c = &h[\"aa\"]; c.name = \"zz\"; print(\"{len(h)}\\n\"); }"
    )
    .error(
        "cannot write the key field `name` through `c` — `name` is one of `h`'s keys, and \
         changing it would leave the element reachable by no key, so the write cannot reach \
         `h`. Re-insert with `h[key] = value`, or bind without `&` to work on a copy at \
         b_ref_reshape_rekey_a_text_key_through_amp_link_is_error:1:124",
    );
}

/// B-Ref-Reshape (g7) — the same text key on a `trie`, the kind that has no other sort.
///
/// Load-bearing rather than repetition: a `trie` keys on ONE `text` field by definition, so
/// before the guard moved there was no spelling of a trie rekey that could be caught.  This
/// is the cell that says the rule reaches the kind it could never reach.
#[test]
fn b_ref_reshape_rekey_a_trie_key_through_amp_link_is_error() {
    code!(
        "struct Nm { name: text, v: integer } \
         fn test() { h: trie<Nm[name]> = [Nm { name: \"aa\", v: 1 }]; \
           c = &h[\"aa\"]; c.name = \"zz\"; print(\"{len(h)}\\n\"); }"
    )
    .error(
        "cannot write the key field `name` through `c` — `name` is one of `h`'s keys, and \
         changing it would leave the element reachable by no key, so the write cannot reach \
         `h`. Re-insert with `h[key] = value`, or bind without `&` to work on a copy at \
         b_ref_reshape_rekey_a_trie_key_through_amp_link_is_error:1:124",
    );
}

/// B-Ref-Reshape (h) — a `&` view of the key a removal REMOVES, on a record-per-element kind.
///
/// `scopes.rs::reshaped_containers` collected a keyed removal only for `Type::Sorted`, and the
/// exclusion of the other four was deliberate with a measurement beside it: *"`hash`, `index`,
/// `spatial` and `trie` give each element a record of its own, so removing one leaves every
/// other key reachable AT THE SAME ADDRESS"*.  That is true, reproduces, and is not what the
/// exclusion was used for — it was measured on a view of ANOTHER element and applied to a view
/// of the REMOVED one (loft#1460).  The cost was silent on both backends:
///
/// ```text
/// c = &h[30];  h[30] = null;  h[70] = Elm{key:70, tag:7};  c.tag = 999;
///   → k70 reads 999, because the insert reused the freed record
/// ```
///
/// ⚠ The fix is NOT "collect the other four as well".  That was built and measured, and it
/// materialises four deliberate corpus controls whose names state the proposition
/// (`test_a_hash_removal_is_not_a_reshape`) — a PLAIN view stops aliasing and its write lands
/// on a copy, trading one silent-wrong for another.  What ends a place on these kinds is not
/// the container but ONE record, so the removal's key and the view's key are compared and a
/// view of a different literal key is spared.  The twin below is that half.
#[test]
fn b_ref_reshape_removing_the_very_key_a_view_names_is_error() {
    code!(
        "struct Elm { key: integer, tag: integer } \
         fn test() { h: hash<Elm[key]> = [Elm { key: 10, tag: 1 }, Elm { key: 30, tag: 3 }]; \
           c = &h[30]; h[30] = null; c.tag = 9; print(\"{len(h)}\\n\"); }"
    )
    .error(
        "cannot remove from `h` while `c` references a place inside it — a removal frees the \
         record its key names, and a later insert can reuse it, so a write through `c` may \
         land on a different element than the one it names. Move it after the last use of \
         `c`, or bind without `&` to work on a copy at \
         b_ref_reshape_removing_the_very_key_a_view_names_is_error:1:1",
    );
}

/// The other half of loft#1460, and the one that says the fix is not the strict version:
/// removing a DIFFERENT literal key leaves the view alone, on the same kind and the same
/// spelling.  Without this cell, collecting the whole container passes the cell above.
#[test]
fn b_ref_reshape_removing_another_key_leaves_a_view_alone() {
    code!(
        "struct Elm { key: integer, tag: integer } \
         fn check() -> integer { h: hash<Elm[key]> = [Elm { key: 10, tag: 1 }, \
           Elm { key: 30, tag: 3 }]; \
           c = &h[30]; h[10] = null; c.tag = 9; (h[30] ?? Elm { key: 0, tag: 0 }).tag }"
    )
    .expr("check()")
    .result(Value::Int(9));
}

/// …and the CONSERVATIVE fallback, in both directions.  A key the compiler cannot read is
/// "could be the same record", never "is a different one" — getting that backwards is how a
/// conservative rule becomes a silent one.  Here the REMOVAL's key is computed.
#[test]
fn b_ref_reshape_a_computed_removal_key_is_still_refused() {
    code!(
        "struct Elm { key: integer, tag: integer } \
         fn pick() -> integer { 30 } \
         fn test() { h: hash<Elm[key]> = [Elm { key: 10, tag: 1 }, Elm { key: 30, tag: 3 }]; \
           c = &h[30]; k = pick(); h[k] = null; c.tag = 9; print(\"{len(h)}\\n\"); }"
    )
    .error(
        "cannot remove from `h` while `c` references a place inside it — a removal frees the \
         record its key names, and a later insert can reuse it, so a write through `c` may \
         land on a different element than the one it names. Move it after the last use of \
         `c`, or bind without `&` to work on a copy at \
         b_ref_reshape_a_computed_removal_key_is_still_refused:1:1",
    );
}

// ── A name read as a value is checked wherever the value is parsed ─────────────────────
//
// A struct field's value and a vector literal's element are parsed straight through
// `parse_operators`, which never met `expression()`'s check that a name READ resolves.  A
// bare unknown name there was reported as "Cannot assign unknown(0)" (a scalar field),
// "`main_vector<unknown>` never resolved" (an element) or NOTHING at all (a collection
// field, whose in-place append then reached codegen with the unresolved variable: an
// internal compiler error).  Each is now the one "Unknown variable", and the value is
// poisoned (@P376) so nothing after it reports the same name again.

#[test]
fn an_unknown_name_as_a_collection_field_value_is_reported() {
    code!("struct V { f: vector<integer> }\nfn test() { w = V { f: undefined_x }; assert(len(w.f) == 0, \"\"); }")
        .error("Unknown variable 'undefined_x' at an_unknown_name_as_a_collection_field_value_is_reported:2:24");
}

#[test]
fn an_unknown_name_as_a_scalar_field_value_is_reported_once() {
    code!("struct Q { k: integer }\nfn test() { q = Q { k: undefined_x }; assert(q.k == 0, \"\"); }")
        .error("Unknown variable 'undefined_x' at an_unknown_name_as_a_scalar_field_value_is_reported_once:2:24");
}

#[test]
fn an_unknown_name_as_a_vector_element_is_reported_once() {
    code!("fn test() { v = [1, undefined_x]; w = [[1], [undefined_y]]; assert(len(v) + len(w) == 0, \"\"); }")
        .error("Unknown variable 'undefined_x' at an_unknown_name_as_a_vector_element_is_reported_once:1:21")
        .error("Unknown variable 'undefined_y' at an_unknown_name_as_a_vector_element_is_reported_once:1:46");
}

#[test]
fn an_unknown_name_assigned_to_a_vector_field_is_reported_once() {
    code!("struct V { f: vector<integer> }\nfn test() { w = V { f: [] }; w.f = undefined_x; w.f += undefined_y; assert(len(w.f) == 0, \"\"); }")
        .error("Unknown variable 'undefined_x' at an_unknown_name_assigned_to_a_vector_field_is_reported_once:2:36")
        .error("Unknown variable 'undefined_y' at an_unknown_name_assigned_to_a_vector_field_is_reported_once:2:56");
}

#[test]
fn a_call_on_a_binding_that_failed_reports_nothing_more() {
    code!("fn test() { x: vector<integer> = undefined_x; assert(len(x) == 0, \"\"); }")
        .error("Unknown variable 'undefined_x' at a_call_on_a_binding_that_failed_reports_nothing_more:1:34");
}

// ── @PLN165 D4: a literal of a generic struct infers its instance ──────────────────────

#[test]
fn a_literal_with_nothing_to_bind_is_refused_naming_the_variable() {
    code!("struct Box<T> { v: T }\nstruct Stack<T> { items: vector<T> }\nfn test() { b = Box {}; s = Stack { items: [] }; c = Box { v: null }; assert(len(s.items) == 0 && b.v == c.v, \"\"); }")
        .error("`Box { … }` cannot tell what T is — no field value names it; give the binding its type, `x: Box<integer> = Box { … }` at a_literal_with_nothing_to_bind_is_refused_naming_the_variable:3:17")
        .error("`Stack { … }` cannot tell what T is — no field value names it; give the binding its type, `x: Stack<integer> = Stack { … }` at a_literal_with_nothing_to_bind_is_refused_naming_the_variable:3:29")
        .error("`Box { … }` cannot tell what T is — no field value names it; give the binding its type, `x: Box<integer> = Box { … }` at a_literal_with_nothing_to_bind_is_refused_naming_the_variable:3:54");
}

#[test]
fn a_literal_binding_one_variable_to_two_types_is_refused() {
    code!("struct Pair<T> { a: T, b: T }\nfn test() { p = Pair { a: 1, b: \"x\" }; assert(p.a == 1, \"\"); }")
        .error("`Pair { … }` binds T to integer through `a` and to text through `b` — a type variable is one type in a literal; give `b` a value of the same type, or give the two fields a variable each at a_literal_binding_one_variable_to_two_types_is_refused:2:17");
}

/// The literal's values are read once to learn their types and then parsed again: what a
/// value reports is said once, and a value that errored adds no refusal of its own.
#[test]
fn a_literal_value_reports_once() {
    code!("struct Box<T> { v: T }\nfn test() { b = Box { v: 1 / 0 }; c = Box { v: undefined_name }; assert(b.v == null && c.v == 0, \"\"); }")
        .warning("Division by constant zero — result is always null at a_literal_value_reports_once:2:33")
        .error("Unknown variable 'undefined_name' at a_literal_value_reports_once:2:48");
}

/// A `|…|` lambda takes its parameter types from where it stands, which the literal has not
/// decided yet: alone it binds nothing, and the refusal names it and both cures.
#[test]
fn a_short_lambda_alone_cannot_bind_a_generic_literal() {
    code!("struct Th<T> { f: fn() -> T }\nfn test() { a = Th { f: || { 42 } }; assert(a.f() == 42, \"\"); }")
        .error("`Th { … }` cannot tell what T is — the `|…|` lambda in `f` takes its types from the field; spell it `fn(…) -> <type> { … }`, or give the binding its type, `x: Th<integer> = Th { … }` at a_short_lambda_alone_cannot_bind_a_generic_literal:2:17");
}

/// @PLN165 E1 — `reverse` is a stdlib METHOD on `vector`: a program's own `reverse` for its own
/// types is a member of the set, and one for `vector` itself is the one body per receiver type
/// that is refused — as for any stdlib method (`clear`).
#[test]
fn a_programs_own_reverse_for_a_vector_is_refused() {
    let s = loft::platform::sep_str();
    code!("fn reverse<T>(v: vector<T>) -> integer { len(v) }\nfn test() { a = [1, 2]; assert(reverse(a) == 2, \"\"); }")
        .error(&format!("Cannot redefine 'reverse' (already defined at default{s}01_code.loft) — a name has one body per receiver type, and `x.reverse(…)` and `reverse(x, …)` would reach different functions; declare it once as a `self` method, which takes both spellings, or rename one at a_programs_own_reverse_for_a_vector_is_refused:1:31"));
}

/// @PLN165 E3 — `insert`'s element is a store into the vector's element slot and converts as
/// every other element write does: a `text` into a `vector<integer>` is refused (it panicked
/// the interpreter), and an unproven narrowing is refused (`300` into a `vector<u8>` stored 0).
#[test]
fn insert_refuses_an_element_of_another_type() {
    code!("fn test() { v = [1, 2]; insert(v, 0, \"x\"); assert(len(v) == 3, \"\"); }")
        .error("insert cannot store text in a vector<integer>; cast it explicitly with 'as integer' at insert_refuses_an_element_of_another_type:1:43");
}

#[test]
fn insert_refuses_an_implicit_narrowing() {
    code!("fn test() { v: vector<u8> = [1, 2]; n = 300; insert(v, 1, n); assert(len(v) == 3, \"\"); }")
        .error("cannot implicitly narrow integer to u8 (may lose data) — give it a fallback with `?? <value>`, or make the destination `u8?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 255`) at insert_refuses_an_implicit_narrowing:1:62");
}

/// @PLN165 E4 — `sort<T: Ordered>` takes what its bound says, so an element without a `<` is
/// refused naming the bound (the special form said "sort is not supported for vector<Q>"), and a
/// generic's unbounded `T` is refused at the call as any bounded generic's is.
#[test]
fn sort_refuses_an_element_that_is_not_ordered() {
    code!("struct Q { x: integer }\nfn test() { q = [Q { x: 2 }, Q { x: 1 }]; q.sort(); assert(len(q) == 2, \"\"); }")
        .error("'Q' does not satisfy interface 'Ordered': missing `operator compare(self: Q, other: Q) -> Ordering` at sort_refuses_an_element_that_is_not_ordered:2:51");
}

#[test]
fn sort_in_a_generic_needs_the_bound() {
    code!("fn g<T>(v: vector<T>) { sort(v) }\nfn test() { g([2, 1]); }")
        .error("'T' does not satisfy interface 'Ordered': missing `operator compare(self: T, other: T) -> Ordering` at sort_in_a_generic_needs_the_bound:1:33");
}

/// `@FR-Op-Bound` — a bound is met by the receiver's OWN operator.  A struct declaring `compare`
/// against two right-hand types makes `compare` an overload set holding every type's members,
/// and a bare `T` fits any member's parameters; it met `Ordered` through `D`'s `compare(D, D)`,
/// so `sort` in an unbounded generic compiled in any program holding such a struct — every
/// program, once the stdlib's `Release` compared against a text.
#[test]
fn another_types_compare_set_does_not_meet_a_bare_variables_bound() {
    code!("struct D { ms: integer }\npub operator compare(self: D, other: D) -> Ordering { self.ms <=> other.ms }\npub operator compare(self: D, other: integer) -> Ordering { self.ms <=> other }\nfn g<T>(v: vector<T>) { sort(v) }\nfn test() { g([2, 1]); }")
        .error("'T' does not satisfy interface 'Ordered': missing `operator compare(self: T, other: T) -> Ordering` at another_types_compare_set_does_not_meet_a_bare_variables_bound:4:33");
}

/// The control: the struct's own `compare(D, D)` still meets `Ordered` for `D`.
#[test]
fn a_types_own_compare_in_a_set_meets_its_bound() {
    code!(
        "struct D { ms: integer }\npub operator compare(self: D, other: D) -> Ordering { self.ms <=> other.ms }\npub operator compare(self: D, other: integer) -> Ordering { self.ms <=> other }\nfn g<T: Ordered>(v: vector<T>) -> vector<T> { sort(v); v }\nfn test() { s = g([D { ms: 3 }, D { ms: 1 }, D { ms: 2 }]); assert(\"{s[0].ms}{s[1].ms}{s[2].ms}\" == \"123\", \"sorted by its own compare\"); }"
    );
}

/// @PLN165 E5 — a `#builtin` method's callback is typed by the special form's hint, in both
/// spellings: over a const collection the element parameter is `const` (loft#1540), so a
/// short lambda's write to it is refused in `v.filter(…)` as in `filter(v, …)`.
#[test]
fn a_builtin_methods_callback_over_a_const_collection_is_const() {
    code!("struct Pt { x: integer, y: integer }\nfn f(v: const vector<Pt>) -> integer { len(v.filter(|p| { p.x = 3; true })) }\nfn test() { assert(f([Pt { x: 1, y: 2 }]) == 1, \"\"); }")
        .error("Cannot modify const parameter 'p'; remove 'const' or use a local copy at a_builtin_methods_callback_over_a_const_collection_is_const:2:67");
}

/// `@FR-I-Map`, `@FR-I-Filter` (@C212) — a combinator never changes its source, so a callback
/// that writes its record parameter is refused where it is handed over: a function, declared
/// above or below, in the call spelling.
#[test]
fn a_map_callback_that_writes_its_parameter_is_refused() {
    code!("struct R { n: integer }\nfn test() { rows = [R { n: 1 }]; b = map(rows, bump); assert(len(b) == 1, \"\"); }\nfn bump(r: R) -> R { r.n = 99; r }")
        .error("map: `bump` writes its parameter `r` — `map` and `filter` never change their source, so the write would be lost; change the elements in a `for` loop, or build the changed value from a copy (`c = r;`) at a_map_callback_that_writes_its_parameter_is_refused:2:48");
}

/// The same for a lambda in the method spelling, and for a write a callee makes.
#[test]
fn a_filter_lambda_that_writes_its_parameter_is_refused() {
    code!("struct R { n: integer }\nfn zero(r: R) { r.n = 0; }\nfn test() { rows = [R { n: 1 }]; b = rows.filter(|r| { zero(r); true }); assert(len(b) == 1, \"\"); }")
        .error("filter: the callback writes its parameter `r` — `map` and `filter` never change their source, so the write would be lost; change the elements in a `for` loop, or build the changed value from a copy (`c = r;`) at a_filter_lambda_that_writes_its_parameter_is_refused:3:50");
}

/// And over a cursor: the write would land in the item the cursor yielded.
#[test]
fn a_map_callback_over_a_cursor_that_writes_its_parameter_is_refused() {
    code!("struct R { n: integer }\nfn test() { rows = [R { n: 1 }]; t = 0; for x in map(rows as iterator<R>, |r| { r.n += 1; r.n }) { t += x; } assert(t == 2, \"\"); }")
        .error("map: the callback writes its parameter `r` — `map` and `filter` never change their source, so the write would be lost; change the elements in a `for` loop, or build the changed value from a copy (`c = r;`) at a_map_callback_over_a_cursor_that_writes_its_parameter_is_refused:2:75");
}

/// And in the method spelling over a cursor, which reaches the library's generator as any
/// method does: a function over a cast cursor, a lambda over a generator.
#[test]
fn a_cursor_methods_callback_that_writes_its_parameter_is_refused() {
    code!("struct R { n: integer }\nfn bump(r: R) -> integer { r.n += 1; r.n }\nfn test() { rows = [R { n: 1 }]; t = 0; for x in (rows as iterator<R>).map(bump) { t += x; } assert(t == 2, \"\"); }")
        .error("map: `bump` writes its parameter `r` — `map` and `filter` never change their source, so the write would be lost; change the elements in a `for` loop, or build the changed value from a copy (`c = r;`) at a_cursor_methods_callback_that_writes_its_parameter_is_refused:3:76");
}

#[test]
fn a_generator_methods_lambda_that_writes_its_parameter_is_refused() {
    code!("struct R { n: integer }\nfn rows() -> iterator<R> { yield R { n: 1 }; }\nfn test() { t = 0; for x in rows().filter(|r| { r.n = 0; true }) { t += x.n; } assert(t == 0, \"\"); }")
        .error("filter: the callback writes its parameter `r` — `map` and `filter` never change their source, so the write would be lost; change the elements in a `for` loop, or build the changed value from a copy (`c = r;`) at a_generator_methods_lambda_that_writes_its_parameter_is_refused:3:43");
}

/// `@FR-I-Map`, `@FR-I-Filter` (@C212) — a `for` over a chain walks its cursor, which has no
/// positions: `#index` is refused there as over any generator, naming `#count`.
#[test]
fn a_for_over_a_chain_has_no_index() {
    code!("fn test() { v = [1, 2, 3]; t = 0; for x in map(v, |x| { x + 1 }) { t += x#index; } assert(t == 3, \"\"); }")
        .error("'x#index' is the position to use with v[i], and this loop walks values without positions (a generator, or a type's next()); use 'x#count' to number them at a_for_over_a_chain_has_no_index:1:81");
}

/// @PLN165 arc E — `#builtin` sends a call to the compiler's special form of the name; it marks
/// a standard-library declaration, and a program's function is its own body.
#[test]
fn a_program_cannot_mark_its_own_function_builtin() {
    code!("fn twice(v: vector<integer>) -> integer { len(v) * 2 }\n#builtin\nfn test() { assert(twice([1]) == 2, \"\"); }")
        .error("#builtin marks a standard-library declaration the compiler lowers itself; a program's function is its own body at a_program_cannot_mark_its_own_function_builtin:2:9");
}

/// @PLN165 D11 — a variable bound only by a callback's return: a `|…|` lambda that answers
/// only `null` names no type, so the call is refused naming the variable (it bound `U` to
/// `null` and minted a `Grid<null>` with no layout).
#[test]
fn a_callback_answering_only_null_binds_no_variable() {
    code!("struct Grid<T> { w: integer, cells: vector<T> }\nfn map_grid<T, U>(g: Grid<T>, f: fn(T) -> U) -> Grid<U> { out: vector<U> = []; for c in g.cells { out += [f(c)]; } Grid { w: g.w, cells: out } }\nfn test() { g = Grid { w: 1, cells: [3] }; r = map_grid(g, |x| { null }); assert(len(r.cells) == 1, \"\"); }")
        .error("`map_grid` cannot tell what U is — no argument's type names it (a `null`, or a lambda that answers only `null`, names none) at a_callback_answering_only_null_binds_no_variable:3:74");
}

/// What a value reports points where its hand-written twin's does: the literal's second read
/// replays the first read's cursor, not the place the first read stopped (after `};`).
#[test]
fn a_generic_literal_reports_where_its_twin_does() {
    code!("struct Box<T> { v: T, w: integer }\nfn test() {\n  b = Box { v: 1,\n            w: \"x\" };\n  assert(b.v == 1, \"\");\n}")
        .error("Cannot assign text to field Box<integer>.w of type integer at a_generic_literal_reports_where_its_twin_does:4:21");
}

/// loft#1621 — a REFUSED `limit(…)` must not be re-reported by `size(n)` as a MISSING one.
///
/// A bound the spec cannot carry is refused and the declaration RECOVERS as the plain
/// `integer` its message recommends. `Parser::check_declared_size` then read that recovered
/// spec, matched `is_signed32_template()` — a PROXY for *"the author wrote no `limit`"*, which
/// cannot tell a recovery from a declaration — and reported the size against the whole
/// `integer` range. That check runs on PASS 1 and a pass-1 error aborts before pass 2, so the
/// wrong message was the ONLY one the author saw: *"`size(2)` holds 65536 values and a plain
/// `integer` has more"*, about a declaration whose 201-value limit fits `size(2)` many times.
///
/// The channel is the harness's own intolerance, not the assertion: `code!` fails on any
/// diagnostic a test does not assert, so asserting the refusal ALONE is what says the size
/// error is gone. A `.loft` `@EXPECT_ERROR` cannot pin this — it asserts presence, the fix is
/// an absence, and both refusal messages are already pinned by cells in
/// `102-expected-errors.loft` that carry no `size`, so an annotation there would match those
/// and assert nothing.  (loft#1621 also carries a sized-alias cell in that file, where the
/// channel is the whole file's error COUNT: before the fix the pass-1 size error aborted the
/// parse and every other annotation in it went unmatched.  Two channels, one fact.)
///
/// ⚠ This cell was written against `limit(-1100, -900) size(2)` — a range wholly below zero,
/// which was refused *"`limit(...)`'s upper bound cannot be negative"*.  loft#1630 made such a
/// range DECLARABLE, so that trigger no longer refuses anything and the cell would have passed
/// while testing nothing.  Re-based on the INVERTED range, which is the refusal loft#1630 added
/// in its place and which reaches the same recovery.
#[test]
fn refused_limit_with_size_reports_the_refusal_and_not_the_size() {
    code!("type Narrow1638 = integer limit(10, 3) size(1);\nfn test() { x: Narrow1638 = 5; print(\"{x}\"); }")
        .error(
            "`limit(10, 3)` holds no value: the lower bound is above the upper one; write the \
             smaller bound first at \
             refused_limit_with_size_reports_the_refusal_and_not_the_size:1:39",
        );
}

/// The other refusal reaching the same recovery: an upper bound past what `IntegerSpec` can
/// carry. It reported the SIZE before and names the bound now — the second shape is what says
/// the fix is at the recovery rather than at one message.
#[test]
fn unrepresentable_limit_with_size_reports_the_bound_and_not_the_size() {
    code!("type Narrow1638b = integer limit(0, 5000000000) size(4);\nfn test() { x: Narrow1638b = 5; print(\"{x}\"); }")
        .error(
            "upper bound 5000000000 is outside the range `limit(...)` can carry (-2147483647 to \
             4294967295); declare it plain `integer`, which holds the full 64-bit range, and \
             check the bound in code at \
             unrepresentable_limit_with_size_reports_the_bound_and_not_the_size:1:48",
        );
}

/// `@FR-L-Narrow-Enc`: four bytes hold the COUNT of `limit(-5, 3000000000)` but neither 4-byte
/// encoding holds both signs past `i32::MAX` — the field read 3000000000 back as -1294967296.
/// Refused at the declaration, with the 8-byte cure; the two ranges each encoding holds pass.
#[test]
fn a_four_byte_range_with_both_signs_past_the_signed_maximum_is_refused() {
    code!("type Mid32 = integer limit(-5, 3000000000) size(4);\nfn test() { x: Mid32 = 5; print(\"{x}\"); }")
        .error(
            "`size(4)` stores a range inside -2147483647..2147483647 or one from 0 to 4294967295, \
             and `limit(-5, 3000000000)` is neither — drop the `size(…)`, which stores it in 8 \
             bytes, or narrow the limit at \
             a_four_byte_range_with_both_signs_past_the_signed_maximum_is_refused:1:51",
        );
    code!(
        "type Top32 = integer limit(0, 4294967295) size(4);\ntype Neg32 = integer limit(-5, 2147483647) size(4);\nfn test() { a: Top32 = 4294967295; b: Neg32 = -5; assert(a == 4294967295 && b == -5, \"{a} {b}\"); }"
    );
}

/// The CONTROL, and the reason the branch guarded above is not removable: a `size(n)` with no
/// `limit(…)` at all still reports exactly that message. A fix that silenced the size check
/// whenever the spec read as a plain `integer` would pass both tests above and lose this one.
#[test]
fn size_with_no_limit_still_names_the_missing_limit() {
    code!("type Narrow1638c = integer size(1);\nfn test() { x: Narrow1638c = 5; print(\"{x}\"); }")
        .error(
            "`size(1)` holds 256 values and a plain `integer` has more — say which values this \
         type holds with `limit(lo, hi)`, or drop the `size(…)` at \
         size_with_no_limit_still_names_the_missing_limit:1:35",
        );
}

/// The second control, and the reason the flag is reset in `parse_typedef` rather than in
/// `parse_type_limit`: a refusal must not silence the NEXT declaration.
///
/// `parse_type_limit` is reached only for the literal type name `integer`, so a reset there
/// never runs for an ALIAS declaration — and the flag, still standing from the refusal above,
/// suppresses its size check. Measured: `type S = i32 size(1)` reports
/// *"`size(1)` holds 256 values and a plain `integer` has more"* on its own and reported
/// NOTHING after a refused declaration. Written as a `code!` cell rather than a `.loft` one
/// because the fact is an error that must still appear, and the file it would live in aborts
/// on the first pass-1 error — which is the refusal.
///
/// ⚠ The first declaration was `limit(-100, -1) size(1)` until loft#1630 made a wholly-negative
/// range declarable.  It then refused nothing, `limit_refused` was never set, and this cell
/// passed while testing NOTHING — the second declaration reports its error either way.  Re-based
/// on the inverted range, which still refuses and still recovers as a plain `integer`.
///
/// Only the SECOND declaration's error is asserted, and that is the whole cell: this source
/// reports exactly one diagnostic, because the size check is pass-1 and its error aborts
/// before pass 2 ever reaches the refusal.  The refusal's own message is pinned by
/// `refused_limit_with_size_reports_the_refusal_and_not_the_size` above, where nothing
/// follows it to abort first.
#[test]
fn a_refused_limit_does_not_silence_the_next_declaration() {
    code!(
        "type Narrow1621a = integer limit(10, 3) size(1);\n\
         type Narrow1621b = i32 size(1);\n\
         fn test() { print(\"x\"); }"
    )
    .error(
        "`size(1)` holds 256 values and a plain `integer` has more — say which values this \
         type holds with `limit(lo, hi)`, or drop the `size(…)` at \
         a_refused_limit_does_not_silence_the_next_declaration:2:31",
    );
}

/// loft#1733 — `Sh.Dot { r: 1 }` names a struct variant through its enum and then gives it
/// fields.  `Sh.Dot` alone is the variant with every field at its default, so the braces are
/// what a reader writes next, and the parser read them as the end of a statement: *"Expect
/// token ;"*.  One error now, naming the constructor spellings, and no cascade after it.
#[test]
fn a_qualified_struct_variant_given_fields_names_the_constructor() {
    code!(
        "enum Sh1733 { Dot { r: integer }, Sq { w: integer } }\n\
         fn test() { x = Sh1733.Dot { r: 1 }; assert(x is Dot, \"dot\"); }"
    )
    .error(
        "`Sh1733.Dot` is the variant with every field at its default, and does not take \
         fields — build it with `Sh1733::Dot { … }` or `Dot { … }` at \
         a_qualified_struct_variant_given_fields_names_the_constructor:2:29",
    );
}

/// loft#2097 — the same refusal when an EARLIER enum also has a variant of that name.  The
/// variant was looked up by its bare name, first declared wins, so `PV2.Item { v: 77 }` was
/// parsed as `PV1`'s `Item` and refused with a field-type error about a field the program
/// never wrote (*"Cannot assign integer to field Item.v of type text"*).
#[test]
fn a_qualified_struct_variant_with_a_shared_name_names_its_own_constructor() {
    code!(
        "enum Pv2097a { NoneA, Item { v: text } }\n\
         enum Pv2097b { NoneB, Item { v: integer } }\n\
         fn test() { b = Pv2097b.Item { v: 77 }; assert(b is Item, \"item\"); }"
    )
    .error(
        "`Pv2097b.Item` is the variant with every field at its default, and does not take \
         fields — build it with `Pv2097b::Item { … }` or `Item { … }` at \
         a_qualified_struct_variant_with_a_shared_name_names_its_own_constructor:3:31",
    );
}

/// The control for the case above: a `{` after a qualified variant is also an `if` body, and
/// one that starts with a typed local declaration begins with the same `name :` tokens.  It
/// must stay a body — and so must one that starts with an assignment.
#[test]
fn a_block_after_a_qualified_struct_variant_is_still_a_block() {
    code!(
        "enum Sh1733b { Dot { r: integer }, Sq { w: integer } }\n\
         fn probe() -> integer {\n\
         \x20 x = Sh1733b.Dot;\n\
         \x20 t = 0;\n\
         \x20 if x == Sh1733b.Dot { r: integer = 5; t += r; }\n\
         \x20 if x == Sh1733b.Dot { t += 10; }\n\
         \x20 t\n\
         }"
    )
    .expr("probe()")
    .result(Value::Int(15));
}

/// `@FR-M-Total` for a guarded multi-pattern arm: a guard can reject, so the arm covers none of
/// its variants, and a match whose only arm is guarded is not exhaustive.
#[test]
fn a_guarded_multi_pattern_arm_covers_nothing() {
    code!(
        "enum Tg { A { v: integer }, B { v: integer } }\n\
         fn test() { t = A { v: 5 }; r = match t { A { v }, B { v } if v > 2 => v }; assert(r == 5, \"r\"); }"
    )
    .error(
        "match on Tg is not exhaustive — missing: A, B; add the missing variants or a '_ =>' \
         wildcard at a_guarded_multi_pattern_arm_covers_nothing:2:40",
    );
}

/// A `for` comprehension beside other elements, in either position, is ONE error naming the form
/// that builds the same vector — it used to say "not yet implemented" and then cascade
/// ("Expect token ;"), or, with the comprehension first, only "Expect token ]".
#[test]
fn a_comprehension_beside_other_elements_is_one_error() {
    code!("fn test() { v = [1, 2]; w = [0, for x in v { x * 10 }]; assert(len(w) == 3, \"w\"); }")
        .error(
            "a `for` comprehension is a whole vector literal and takes no other elements beside \
             it — build it on its own, `[for x in v { … }]`, and add the others with `+=` at \
             a_comprehension_beside_other_elements_is_one_error:1:33",
        )
        .warning(
            "Variable v is never read at a_comprehension_beside_other_elements_is_one_error:1:16",
        );
    code!("fn test() { v = [1, 2]; w = [for x in v { x * 10 }, 5]; assert(len(w) == 3, \"w\"); }")
        .error(
            "a `for` comprehension is a whole vector literal and takes no other elements beside \
             it — build it on its own, `[for x in v { … }]`, and add the others with `+=` at \
             a_comprehension_beside_other_elements_is_one_error:1:51",
        );
}

/// A captured receiver as a `par` worker names the method and a cure that compiles: a context
/// argument must be a scalar, so the receiver itself cannot be passed.
#[test]
fn a_par_method_on_a_captured_value_names_the_scalar_route() {
    code!(
        "struct Cp { k: integer }\n\
         fn scale(self: Cp, e: integer) -> integer { self.k * e }\n\
         fn test() { c = Cp { k: 3 }; v = [1, 2]; s = 0; for a in v par(b=c.scale(a), 2) { s += b; } assert(s == 9, \"s\"); }"
    )
    .error(
        "a parallel worker is a function, not a method of a captured value (`c.scale(…)`) — read \
         what `scale` needs from `c` into scalars first, and pass them after the element to a \
         function: `f(a, k)` at a_par_method_on_a_captured_value_names_the_scalar_route:3:77",
    )
        .warning("Variable c is never read at a_par_method_on_a_captured_value_names_the_scalar_route:3:16");
}

// The narrowing rules across the ways a value reaches a narrow slot — the value cells are in
// `tests/scripts/a-narrow-slot-is-checked-wherever-a-value-reaches-it.loft`.

// A tuple literal's member that does not fit its declared narrow member is refused, as the member
// write `t.1 = 256` already was (formal/types.md D-types-10).
#[test]
fn a_tuple_literal_member_that_does_not_fit_is_refused() {
    code!("fn test() {\n  t: (integer, u8) = (1, 256);\n  println(\"{t.1}\");\n}")
        .error("cannot implicitly narrow integer to u8 (may lose data) — give it a fallback with `?? <value>`, or make the destination `u8?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 255`) at a_tuple_literal_member_that_does_not_fit_is_refused:2:31");
}

// A tuple whose member TYPE is wider than the slot's is refused by member (D-types-10).
#[test]
fn a_tuple_of_a_wider_member_type_is_refused() {
    code!("fn test() {\n  n = 3 + len(\"\");\n  a = (1, n);\n  t: (integer, u8) = a;\n  println(\"{t.1}\");\n}")
        .error("cannot implicitly narrow member 1 (integer) to u8 (may lose data) — build the tuple with a value that fits, or make the member `u8?` so a value that does not fit reads null at a_tuple_of_a_wider_member_type_is_refused:4:24");
}

// A `??` default is stored into the slot, so a constant default must fit it (D-types-11).
#[test]
fn a_coalesce_default_that_does_not_fit_is_refused() {
    code!("fn g(n: integer) -> integer? { if n > 0 { n } else { null } }\nfn test() {\n  x: u8 = g(0) ?? 300;\n  println(\"{x}\");\n}")
        .error("the `??` default (300) does not fit u8 — it is stored when the value is absent or does not fit, so give a default within u8's range at a_coalesce_default_that_does_not_fit_is_refused:3:23");
}

// …and a default of a wider TYPE is refused, as the same value stored directly is (D-types-11).
#[test]
fn a_coalesce_default_of_a_wider_type_is_refused() {
    code!("fn g(n: integer) -> integer? { if n > 0 { n } else { null } }\nfn test() {\n  big = 1000 + len(\"\");\n  x: u8 = g(0) ?? big;\n  println(\"{x}\");\n}")
        .error("the `??` default (integer) does not fit u8 — it is stored when the value is absent or does not fit, so give a default within u8's range at a_coalesce_default_of_a_wider_type_is_refused:4:23");
}

// A struct field default is a store into the field and meets its type (D-types-12).
#[test]
fn a_field_default_that_does_not_fit_is_refused() {
    code!("struct S { f: u8 = 256, k: integer }\nfn test() {\n  s = S { k: 1 };\n  println(\"{s.f}\");\n}")
        .error("cannot implicitly narrow integer to u8 (may lose data) — give it a fallback with `?? <value>`, or make the destination `u8?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 255`) at a_field_default_that_does_not_fit_is_refused:1:24");
}

// An `if` whose arms all fit is a fitting value (D-types-13); one arm that does not is still refused.
#[test]
fn an_arm_that_does_not_fit_is_refused() {
    code!("fn test() {\n  c = len(\"ab\") > 1;\n  x: u8 = if c { 256 } else { 3 };\n  println(\"{x}\");\n}")
        .error("cannot implicitly narrow integer (here 3..=256) to u8 (may lose data) — give it a fallback with `?? <value>`, or make the destination `u8?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 255`) at an_arm_that_does_not_fit_is_refused:3:35");
}

// `@FR-I-Sub` — a range flows implicitly only into one that CONTAINS it, and a same-width sign
// change is no containment.  The widening cells are in
// `tests/scripts/a-narrow-integer-widens-into-any-superset.loft`.
#[test]
fn a_signed_value_does_not_widen_into_an_unsigned_one() {
    code!("fn test() {\n  a: i8 = -5;\n  x: u8 = a;\n  println(\"{x}\");\n}")
        .error("cannot implicitly narrow i8 to u8 (may lose data) — give it a fallback with `?? <value>`, or make the destination `u8?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 255`) at a_signed_value_does_not_widen_into_an_unsigned_one:3:13");
}

#[test]
fn an_unsigned_value_does_not_widen_into_a_signed_one_of_its_width() {
    code!("fn g(p: i16) -> integer { p }\nfn test() {\n  a: u16 = 40000;\n  println(\"{g(a)}\");\n}")
        .error("cannot implicitly narrow u16 to i16 (may lose data) — give it a fallback with `?? <value>`, or make the destination `i16?` so a value that does not fit reads null, or make the value provably fit with a mask (`& 32767`) at an_unsigned_value_does_not_widen_into_a_signed_one_of_its_width:4:18");
}

// `@FR-G-Scope`, `@C175` — an interface is a generic BOUND, never a value type.  Both positions named
// something else: an annotated local drew `Expect token ;`, a parameter `Expecting a type` and a
// call-site `Too many parameters` after it.  One error each now, naming the interface and the
// bound that replaces it.
#[test]
fn an_interface_as_a_local_type_names_the_bound() {
    code!(
        "interface Sizable { fn size(self: Self) -> integer }\n\
         struct Bx { w: integer }\n\
         fn size(self: Bx) -> integer { self.w }\n\
         fn test() {\n  x: Sizable = Bx { w: 3 };\n  println(\"{x.size()}\");\n}"
    )
    .error(
        "`Sizable` is an interface, not a type — a value always has a concrete type, and an \
         interface only constrains one.  Take a type variable bounded by it, `fn f<T: \
         Sizable>(x: T)`, or name the concrete type at \
         an_interface_as_a_local_type_names_the_bound:5:15",
    );
}

#[test]
fn an_interface_as_a_parameter_type_names_the_bound() {
    code!(
        "interface Sizable { fn size(self: Self) -> integer }\n\
         struct Bx { w: integer }\n\
         fn size(self: Bx) -> integer { self.w }\n\
         fn show(x: Sizable) -> integer { x.size() }\n\
         fn test() {\n  println(\"{show(Bx { w: 3 })}\");\n}"
    )
    .error(
        "`Sizable` is an interface, not a type — a value always has a concrete type, and an \
         interface only constrains one.  Take a type variable bounded by it, `fn f<T: \
         Sizable>(x: T)`, or name the concrete type at \
         an_interface_as_a_parameter_type_names_the_bound:4:20",
    );
}

// A bare variant of ANOTHER enum, where the target has an enum type.  The no-context sentence
// ("has no type here … give the target an enum type") told the author to do what they had done,
// and its recovery typed the value as the other enum, so `cannot change type from Direction to
// Compass` followed.  One error now, naming both enums.
#[test]
fn a_variant_of_another_enum_names_both_enums() {
    code!(
        "enum Direction { North, South }\n\
         enum Compass { Up, Down }\n\
         fn test() {\n  d: Direction = Up;\n  println(\"{d}\");\n}"
    )
    .error(
        "'Up' is not a variant of 'Direction' — it belongs to 'Compass'. Write one of \
         'Direction''s variants (North, South), or give the target the type 'Compass' at \
         a_variant_of_another_enum_names_both_enums:4:21",
    );
}

// A field capture followed by `and` / `or`: the capture binds for the body alone, so the fault
// is combining it with a condition — not a missing block, which is what the message said.
#[test]
fn a_capture_combined_with_a_condition_names_the_nesting() {
    code!(
        "enum Shape { Circle { radius: integer }, Square { side: integer } }\n\
         fn test() {\n  s = Circle { radius: 5 };\n  if s is Circle { radius } and radius > 3 {\n    println(\"big {radius}\");\n  }\n}"
    )
    .error(
        "a field capture cannot be combined with a condition — `is Circle { radius }` binds its \
         fields for the body that follows it, and nowhere else.  Nest the test, `if s is Circle \
         { radius } { if … { … } }`, or use a `match` guard, `match s { Circle { radius } if … \
         => …, _ => … }` at a_capture_combined_with_a_condition_names_the_nesting:4:32",
    );
}

// The narrowing refusal's checked-cast cure for an inline `limit` field is a spelling the parser
// reads: it printed `as integer(0, 1000000)?`, the type's key, which does not parse.  The cure
// as printed compiles (`tests/scripts/a-limit-narrowing-cure-compiles-as-printed.loft`).
#[test]
fn a_limit_narrowing_cure_is_a_spelling_that_parses() {
    code!(
        "struct S { v: integer limit(0, 1000000) }\n\
         fn test() {\n  n = 5000;\n  s = S { v: n };\n  println(\"{s.v}\");\n}"
    )
    .error(
        "cannot implicitly narrow integer to integer limit(0, 1000000) (may lose data) — give \
         it a fallback with `?? <value>`, or make the destination `integer limit(0, 1000000)?` \
         so a value that does not fit reads null, or make the value provably fit with a mask \
         (`& 524287`) at a_limit_narrowing_cure_is_a_spelling_that_parses:4:17",
    );
}

// A function body whose last statements follow a `return` cannot fall off its end: the
// unreachable-code warning is the one diagnostic, with no false `got void on return` beside it.
#[test]
fn statements_after_a_return_do_not_make_the_body_fall_off() {
    code!(
        "fn f() -> integer { return 3; println(\"after\"); }\nfn test() {\n  println(\"{f()}\");\n}"
    )
    .warning(
        "Unreachable code after return at \
             statements_after_a_return_do_not_make_the_body_fall_off:1:31",
    );
}

// `@FR-B-Ref-Reshape` — a new value for a vector ends every place inside the old one, so it is
// refused as a REPLACEMENT while a `&` link into the vector is live, never as the appends that
// fill the new store ("cannot grow `v`").
#[test]
fn replacing_a_container_under_a_live_link_says_replace() {
    code!(
        "struct R { n: integer }\n\
         fn test() {\n  v = [R { n: 1 }, R { n: 2 }];\n  c = &v[0];\n  v = [R { n: 5 }];\n  println(\"{c.n}\");\n}"
    )
    .error(
        "cannot give `v` a new value while `c` references a place inside it — `c` names a \
         place inside `v`, and replacing `v` leaves that place with nothing to point at. \
         Move it after the last use of `c`, or bind without `&` to work on a copy at \
         replacing_a_container_under_a_live_link_says_replace:5:1",
    );
}

// `@FR-B-Ref-Reshape` — an EMPTY literal is a new value too: nothing is appended, and a write
// through the link would be lost all the same.
#[test]
fn emptying_a_container_under_a_live_link_says_replace() {
    code!(
        "struct R { n: integer }\n\
         fn test() {\n  v = [R { n: 1 }, R { n: 2 }];\n  c = &v[0];\n  v = [];\n  c.n = 9;\n  println(\"{len(v)}\");\n}"
    )
    .error(
        "cannot give `v` a new value while `c` references a place inside it — `c` names a \
         place inside `v`, and replacing `v` leaves that place with nothing to point at. \
         Move it after the last use of `c`, or bind without `&` to work on a copy at \
         emptying_a_container_under_a_live_link_says_replace:5:1",
    );
}

// `@FR-B-Ref-Reshape` — a keyed collection's refill is seen as its inserts, and is named as the
// replacement the line performs.
#[test]
fn replacing_a_hash_under_a_live_link_says_replace() {
    code!(
        "struct K { k: text, n: integer }\n\
         fn test() {\n  h: hash<K[k]> = [K { k: \"a\", n: 1 }];\n  c = &h[\"a\"];\n  h = [K { k: \"b\", n: 5 }];\n  println(\"{c.n}\");\n}"
    )
    .error(
        "cannot give `h` a new value while `c` references a place inside it — `c` names an \
         element of the value `h` held before, so a write through `c` would no longer reach \
         `h`. Move it after the last use of `c`, or bind without `&` to work on a copy at \
         replacing_a_hash_under_a_live_link_says_replace:5:1",
    );
}

// An `if` range check does not narrow a value's type, so the narrowing refusal inside one must
// not offer it as the cure; the cures it does print are the ones that compile in a non-null
// slot (`tests/scripts/a-narrowing-cure-compiles-where-it-is-offered.loft` compiles each).
#[test]
fn a_narrowing_refusal_offers_no_range_check() {
    code!("fn test() {\n  x = 200 + len(\"\");\n  if x >= 0 and x <= 255 { b: u8 = x; println(\"{b}\"); }\n}")
        .error(
            "cannot implicitly narrow integer to u8 (may lose data) — give it a fallback with \
             `?? <value>`, or make the destination `u8?` so a value that does not fit reads \
             null, or make the value provably fit with a mask (`& 255`) at \
             a_narrowing_refusal_offers_no_range_check:3:38",
        );
}

// A range no `2^k - 1` mask fits (it excludes 0) is offered no mask at all.
#[test]
fn a_range_that_excludes_zero_is_offered_no_mask() {
    code!("struct S { v: integer limit(10, 20) }\nfn test() {\n  n = 15 + len(\"\");\n  s = S { v: n };\n  println(\"{s.v}\");\n}")
        .error(
            "cannot implicitly narrow integer to integer limit(10, 20) (may lose data) — give it \
             a fallback with `?? <value>`, or make the destination `integer limit(10, 20)?` so a \
             value that does not fit reads null at a_range_that_excludes_zero_is_offered_no_mask:4:17",
        );
}

// The explicit-cast refusal: its fallback is spelled directly after the cast (that `??` is the
// one that arms it), and its mask with the parentheses `as` needs.
#[test]
fn a_narrowing_cast_refusal_spells_cures_that_parse() {
    code!("fn test() {\n  x = 200 + len(\"\");\n  b: u8 = x as u8;\n  println(\"{b}\");\n}").error(
        "narrowing cast from integer to u8 may not fit at runtime; use `u8?` for a checked \
             cast (value or null), give it a fallback with `as u8 ?? <value>`, or mask it first, \
             `(<value> & 255) as u8` at a_narrowing_cast_refusal_spells_cures_that_parse:3:19",
    );
}

// A radix letter in the wrong case is a format spec error naming the letter meant, not an
// unknown variable with an upper-case-local advice beside it.
#[test]
fn an_upper_case_radix_is_an_unknown_spec() {
    code!("fn test() {\n  println(\"{42:B}\");\n}").error(
        "`B` is not a format spec — the spec is lower-case `b`.  The specs are `d` (decimal), \
         `b` (binary), `o` (octal), `x` / `X` (hex), `e` (exponent) and `j` (JSON), after an \
         optional width — a number, or a variable in scope at an_upper_case_radix_is_an_unknown_spec:2:19",
    );
}

// A name that is neither a spec nor a value in scope says so; a variable still supplies a width.
#[test]
fn an_unknown_name_in_a_format_spec_is_an_unknown_spec() {
    code!("fn test() {\n  println(\"{42:hex}\");\n}").error(
        "`hex` is not a format spec.  The specs are `d` (decimal), `b` (binary), `o` (octal), \
         `x` / `X` (hex), `e` (exponent) and `j` (JSON), after an optional width — a number, or \
         a variable in scope at an_unknown_name_in_a_format_spec_is_an_unknown_spec:2:21",
    );
    code!("fn test() {\n  w = 5;\n  assert(\"{42:w}\" == \"   42\", \"a variable width\");\n}");
}

// loft#1796 — `@FR-N-Reserve`: a nullable narrow slot holds its USABLE range (`u8?` is
// 0..=254; 255 is its null), so a CONSTANT outside it could only ever be stored as null.
// Every position that stores into such a slot refuses it: the declaration, a reassignment, a
// struct literal field, a call argument and a return tail.  The vector literal element is
// pinned by tests/scripts/1796-…-element.loft instead: this harness's shared cached stdlib
// takes another conversion path for it than the compiler does (cold or warm).
#[test]
fn a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_in_every_position() {
    code!(
        "struct R { b: u8? }
fn f(p: u8?) -> boolean { p == null }
fn g() -> u8? {
  255
}
fn test() {
  a: u8? = 255;
  a = 300;
  r = R { b: 255 };
  c = f(255);
  assert(a == null && r.b == null && c && g() == null, \"\");
}"
    )
    // the return tail
    .error("255 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_in_every_position:4:3")
    // the fixture reassigns `a` before reading it, which the dead-assignment lint reports
    .warning("Dead assignment — 'a' is overwritten before being read at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_in_every_position:7:16")
    // the declaration
    .error("255 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_in_every_position:7:16")
    // a reassignment
    .error("300 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_in_every_position:8:11")
    // a struct literal field
    .error("255 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_in_every_position:9:19")
    // a call argument
    .error("255 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_in_every_position:10:14");
}

// loft#1796 — `@FR-N-Reserve` for a DEFAULT: a nullable narrow field's or parameter's default
// is a store into that slot, so a constant outside its usable range is refused there too —
// once, although the default is converted both where it is written and in the function it is
// hoisted into.  A `limit` range keeps every value (it widens rather than reserving a code), so
// its message names the range it holds and no reserved null.
#[test]
fn a_nullable_narrow_field_default_that_cannot_fit_is_refused() {
    code!(
        "type Lim = integer limit(0, 10);
struct D { a: u8? = 300, b: Lim? = 12, e: u16? = 70000 }
fn p(a: u8? = 255) -> text { \"{a}\" }
fn test() {
  d = D {};
  assert(\"{d.a} {d.b} {d.e} {p()}\" == \"\", \"\");
}"
    )
    // the u8? field default
    .error("300 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_nullable_narrow_field_default_that_cannot_fit_is_refused:2:25")
    // the `limit` field default, which reserves no code
    .error("12 does not fit `Lim?` — it holds 0..=10, so this constant would be stored as null.  Use a wider type at a_nullable_narrow_field_default_that_cannot_fit_is_refused:2:39")
    // the u16? field default
    .error("70000 does not fit `u16?` — a nullable u16 holds 0..=65534 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u16`, which holds its whole range at a_nullable_narrow_field_default_that_cannot_fit_is_refused:2:57")
    // the parameter default
    .error("255 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_nullable_narrow_field_default_that_cannot_fit_is_refused:3:19");
}

// loft#1796 — `@FR-N-Reserve` through a JOIN: the constant a nullable narrow slot cannot hold
// is refused wherever the value that reaches the slot can BE that constant — an arm of an `if`
// or a `match` (at any depth: an arm of an arm, an `else if`, an arm whose block ends in it)
// and the default of a `??` (in a chain, or an `if` standing as the default).  Each store is
// refused once, naming its first constant that does not fit; the fitting shapes beside them
// compile (tests/scripts/1796-a-constant-a-nullable-narrow-slot-cannot-hold-is-refused.loft).
#[test]
fn a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_through_a_join() {
    code!(
        "fn g(n: integer) -> integer? { if n > 0 { n } else { null } }
fn test() {
  c = len(\"ab\") > 1;
  k = len(\"a\");
  a: u8? = if c { 255 } else { 3 };
  b: u8? = if !c { 1 } else if k == 2 { 2 } else { -1 };
  d: u8? = if c { if k == 1 { 400 } else { 5 } } else { 6 };
  e: u8? = match k { 1 => 300, _ => 2 };
  f: u8? = match k { 1 => { k += 1; 256 }, _ => 2 };
  h: u8? = g(0) ?? 300;
  i: u8? = g(0) ?? g(-1) ?? 999;
  j: i8? = g(0) ?? (if c { 7 } else { -128 });
  assert(\"{a}{b}{d}{e}{f}{h}{i}{j}\" == \"\", \"\");
}"
    )
    // an `if`'s then arm
    .error("255 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_through_a_join:5:36")
    // an `else if` chain's last arm
    .error("-1 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_through_a_join:6:57")
    // an arm of an arm
    .error("400 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_through_a_join:7:61")
    // a `match` arm
    .error("300 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_through_a_join:8:41")
    // a `match` arm whose block ends in it
    .error("256 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_through_a_join:9:53")
    // a `??` default
    .error("300 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_through_a_join:10:24")
    // a `??` chain's last default
    .error("999 does not fit `u8?` — a nullable u8 holds 0..=254 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `u8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_through_a_join:11:33")
    // an `if` standing as a `??` default, into an `i8?`
    .error("-128 does not fit `i8?` — a nullable i8 holds -127..=127 (the remaining code is its null), so this constant would be stored as null.  Use a wider nullable type, or the non-null `i8`, which holds its whole range at a_constant_a_nullable_narrow_slot_cannot_hold_is_refused_through_a_join:12:47");
}

// @PLN182 — `operator` definitions are checked where they are written (`@FR-Op-Def`), and a
// plain `fn compare` does not make `<` work (`@FR-Op-Mark`).

#[test]
fn operator_with_a_name_that_backs_nothing() {
    code!("struct P { v: integer }\npub operator frob(self: P, other: P) -> Ordering { self.v <=> other.v }\nfn test() { }")
        .error("`frob` is not an operator: `operator` takes the name of the form it backs — `compare` for `<`, `<=`, `>` and `>=`, `plus` for `+`, `minus` for `-`, `times` for `*`, `divided_by` for `/`, `remainder` for `%`, `negate` for a unary `-`, `next` for `for e in x`, `to_text` for `\"{x}\"`, `to_<type>` for `x as <type>`; declare an ordinary method with `fn` at operator_with_a_name_that_backs_nothing:2:51");
}

#[test]
fn operator_of_a_form_not_built_yet() {
    code!("struct P { v: integer }\noperator power(self: P, e: integer) -> P { P { v: self.v * e } }\nfn test() { }")
        .error("`operator power` will back `**`, which a type cannot define yet; declare it with `fn` as an ordinary method for now at operator_of_a_form_not_built_yet:2:43");
}

/// `@FR-Op-Shape` — `operator compare` answers an `Ordering`, never a nullable one: the shape
/// check peels `.base()` and states the nullability question itself (`@FR-N-Shape`).
#[test]
fn operator_compare_answering_a_nullable_ordering_is_refused() {
    code!("struct P { v: integer }\noperator compare(self: P, o: P) -> Ordering? { self.v <=> o.v }\nfn test() { }")
        .error("`operator compare` takes `self` and the value it is compared with, and answers an `Ordering`: `operator compare(self: P, other: P) -> Ordering` at operator_compare_answering_a_nullable_ordering_is_refused:2:47");
}

#[test]
fn operator_compare_without_self() {
    code!("struct P { v: integer }\noperator compare(a: P, b: P) -> Ordering { a.v <=> b.v }\nfn test() { }")
        .error("`operator compare` is a method: its first parameter is `self`, the type `<` is written on — `operator compare(self: T, other: T) -> Ordering` at operator_compare_without_self:2:43");
}

#[test]
fn operator_compare_of_the_wrong_shape() {
    code!("struct P { v: integer }\noperator compare(self: P, other: P) -> integer { self.v - other.v }\nfn test() { }")
        .error("`operator compare` takes `self` and the value it is compared with, and answers an `Ordering`: `operator compare(self: P, other: P) -> Ordering` at operator_compare_of_the_wrong_shape:2:49");
}

#[test]
fn a_plain_compare_does_not_make_less_than_work() {
    code!("struct P { v: integer }\nfn compare(self: P, other: P) -> Ordering { self.v <=> other.v }\nfn test() { a = P { v: 1 }; b = P { v: 2 }; assert(a < b, \"lt\"); }")
        .error("`P` has a method `compare`, but `<` reaches only one written with `operator`: declare it `operator compare(self: P, other: P) -> Ordering` at a_plain_compare_does_not_make_less_than_work:3:58");
}

#[test]
fn a_plain_plus_does_not_make_plus_work() {
    code!("value struct Du { ms: integer }\nfn plus(self: Du, o: Du) -> Du { Du { ms: self.ms + o.ms } }\nfn test() { a = Du { ms: 1 }; b = a + a; assert(b.ms == 2, \"p\"); }")
        .error("`Du` has a method `plus`, but `+` reaches only one written with `operator`: declare it `operator plus(self: Du, other: Du) -> Du` at a_plain_plus_does_not_make_plus_work:3:41");
}

/// A refused cast names its target with the type's arguments (`vector<text>`), not only the
/// first identifier of it.
#[test]
fn a_refused_cast_names_the_whole_target_type() {
    code!("fn test() { x = 1; v = x as vector<text>; _ = v; }")
        .error("Unknown cast from integer to vector<text> at a_refused_cast_names_the_whole_target_type:1:42");
}

/// An unknown loop attribute is named as written — the variable and the attribute — and the
/// list offers only attributes that exist: it once named the variable as the attribute
/// (`'#x'`), and `#last` is one of them (`@FR-I-Last`).
#[test]
fn an_unknown_loop_attribute_is_named_as_written() {
    code!("fn test() { s = \"\"; for x in [1, 2] { l = x#size; s += \"{l}\"; } }")
        .error("Unknown loop attribute 'x#size'; use #index, #count, #first, #last, #after, #remove, or #break at an_unknown_loop_attribute_is_named_as_written:1:50");
}

/// `@FR-F-Mark`, @C199 — a deviation marker carries its reason: one above a routine with no
/// text is refused, naming the form to write.
#[test]
fn a_deviation_marker_without_its_reason_is_refused() {
    code!("#long\nfn f() -> integer { 1 }\nfn test() { assert(f() == 1, \"f\"); }")
        .error("`#long` says why it is one routine, as a text after it: `#long \"<why it is one routine>\"` at a_deviation_marker_without_its_reason_is_refused:1:1");
}

/// `@FR-F-Mark`, @C199 — a marker changes no answer: a marked routine and a marked loop run as
/// unmarked ones.
#[test]
fn a_deviation_marker_changes_no_answer() {
    code!(
        "#recursive \"n falls\"\nfn d(n: integer) -> integer { if n <= 0 { 0 } else { d(n - 1) + 1 } }\nfn test() {\n  n = 0;\n  s = 1;\n  #ends \"n reaches 3\"\n  while n < 3 { n += s; }\n  assert(d(n) == 3, \"d\");\n}"
    );
}

/// @PLN244 step 1 — the coding standard's census (`LOFT_CS_CENSUS`, `src/cs_census.rs`) names
/// one site of each kind it counts, and a marked routine or loop (@C199) as `marked`.
/// Every later step's warning is sized by this census, so a kind it stops seeing would
/// under-size that step without a sound.  Two parameters on one line are two sites.
#[test]
fn the_coding_standard_census_names_each_kind() {
    let long_body = "  s += 1;\n".repeat(100);
    let src = format!(
        "struct Box {{ items: vector<integer>, f: fn(integer) -> integer }}
struct Walk {{ n: integer }}
operator next(self: Walk) -> integer? {{ if self.n >= 3 {{ null }} else {{ self.n += 1; self.n }} }}
fn even(n: integer) -> boolean {{ if n == 0 {{ true }} else {{ odd(n - 1) }} }}
fn odd(n: integer) -> boolean {{ if n == 0 {{ false }} else {{ even(n - 1) }} }}
#recursive \"n falls\"
fn down(n: integer) -> integer {{ if n <= 0 {{ 0 }} else {{ down(n - 1) + 1 }} }}
fn apply(g: fn(integer) -> integer, h: fn(integer) -> integer, x: integer) -> integer {{ h(g(x)) }}
fn total(b: Box) -> integer {{ s = 0; for x in b.items {{ s += x; }} s }}
fn grow(b: Box) {{ b.items += [1]; }}
fn answer() -> integer {{ 42 }}
fn gen(n: integer) -> iterator<integer> {{ for i in 0..n {{ yield i; }} }}
fn long() -> integer {{
  s = 0;
{long_body}  s
}}
fn main() {{
  b = Box {{ items: [1, 2], f: fn(x: integer) -> integer {{ x + 1 }} }};
  grow(b);
  answer();
  n = 0; s = 1;
  #ends \"n reaches 3\"
  while n < 3 {{ n += s; }}
  while true {{ n += 1; if n > 5 {{ break; }} }}
  for i in 0.. {{ if i > 2 {{ break; }} }}
  for w in Walk {{ n: 0 }} {{ n += w; }}
  for g in gen(3) {{ n += g; }}
  for i in 0..3 {{ n += i; }}
  println(\"{{even(4)}} {{down(3)}} {{apply(b.f, b.f, 1)}} {{total(b)}} {{n}} {{long()}} {{count(b)}}\");
}}
fn count(b: Box?) -> integer {{ if b == null {{ 0 }} else {{ len(b!.items) }} }}
enum Hue {{ Red, Green, Blue }}
fn closed(k: integer) -> integer {{ s = 0; for i in 0..=k {{ s += i; }} for h in Red..Blue {{ s += 1; }} s }}
"
    );
    let dir = std::env::temp_dir().join("loft_cs_census");
    loft::file_access::create_dir_all(&dir).expect("probe dir");
    let path = dir.join("kinds.loft");
    std::io::Write::write_all(
        &mut loft::file_access::create(&path).expect("create probe"),
        src.as_bytes(),
    )
    .expect("write probe");
    let out = loft::platform::process::harness_command(env!("CARGO_BIN_EXE_loft"))
        .arg("--check")
        .arg(&path)
        .env("LOFT_CS_CENSUS", "1")
        .env("LOFT_NO_CACHE", "1")
        .output()
        .expect("spawn loft");
    let err = String::from_utf8_lossy(&out.stderr);
    let sites: Vec<(&str, u32, &str, &str)> = err
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\t').collect();
            let line = c.get(2)?.rsplit(':').next()?.parse().ok()?;
            (c[0] == "cs").then(|| (c[1], line, c[3], *c.get(4).unwrap_or(&"")))
        })
        .collect();
    let want: &[(&str, u32, &str, &str)] = &[
        ("recursive", 4, "even", ""),
        ("recursive", 5, "odd", ""),
        ("recursive", 7, "down", "marked"),
        ("calls-fn-value", 8, "apply", ""),
        ("fn-param", 8, "apply", "g: fn(integer) -> integer"),
        ("fn-param", 8, "apply", "h: fn(integer) -> integer"),
        ("fn-field", 1, "Box", "f: fn(integer) -> integer"),
        ("no-const", 9, "total", "b: Box"),
        ("no-const", 131, "count", "b: Box?"),
        ("long", 13, "long", "104 lines"),
        ("dropped", 120, "main", "answer -> integer"),
        ("while", 123, "main", "marked"),
        ("while-true", 124, "main", ""),
        ("for-open-range", 125, "main", ""),
        ("for-iterator", 126, "main", ""),
        ("for-generator", 127, "main", ""),
    ];
    for w in want {
        assert!(sites.contains(w), "missing {w:?} in:\n{err}");
    }
    assert_eq!(
        sites.len(),
        want.len(),
        "an extra site (a closed range on line 128 or 133, an enum range, `grow`'s write, a stdlib routine):\n{err}"
    );
}

/// `@FR-Op-Name`, @C176 — an `operator` definition is reached only through its form: a call of
/// its name is refused naming the form, once, with nothing after it about the call's value.
#[test]
fn an_operator_called_by_name_is_refused_naming_the_form() {
    code!("value struct Du { ms: integer }\noperator plus(self: Du, o: Du) -> Du { Du { ms: self.ms + o.ms } }\nfn test() { a = Du { ms: 1 }; assert(a.plus(a).ms == 2, \"p\"); }")
        .error("`plus` is an `operator` definition and is not called by name — write `a + b` at an_operator_called_by_name_is_refused_naming_the_form:3:45");
}

#[test]
fn operator_plus_without_self() {
    code!("value struct Du { ms: integer }\noperator plus(a: Du, b: Du) -> Du { Du { ms: a.ms + b.ms } }\nfn test() { }")
        .error("`operator plus` is a method: its first parameter is `self`, the type `+` is written on — `operator plus(self: T, other: U) -> V` at operator_plus_without_self:2:36");
}

#[test]
fn operator_plus_of_the_wrong_shape() {
    code!("value struct Du { ms: integer }\noperator plus(self: Du) -> Du { self }\nfn test() { }")
        .error("`operator plus` takes `self` and the right operand of `+`, and answers the result: `operator plus(self: Du, other: U) -> V` at operator_plus_of_the_wrong_shape:2:32");
}

#[test]
fn operator_times_on_a_built_in_type() {
    code!("operator times(self: integer, k: text) -> integer { self + len(k) }\nfn test() { }")
        .error("`operator times` defines `*` for a type of its own package, and `integer` is not one; a built-in type already has its arithmetic; a built-in `self` takes a definition only where the other operand is a struct or enum of this package at operator_times_on_a_built_in_type:1:52");
}

#[test]
fn a_plain_next_does_not_drive_for() {
    code!("struct C { n: integer }\nfn next(self: C) -> integer? { if self.n > 0 { null } else { 1 } }\nfn test() { for x in C { n: 0 } { assert(x > 0, \"x\"); } }")
        .error("`C` has a method `next`, but `for` reaches only one written with `operator`: declare it `operator next(self: C) -> …` at a_plain_next_does_not_drive_for:3:34");
}

#[test]
fn a_plain_to_text_does_not_drive_formatting() {
    code!("struct M { c: integer }\nfn to_text(self: M) -> text { \"m{self.c}\" }\nfn test() { m = M { c: 1 }; assert(\"{m}\" == \"m1\", \"m\"); }")
        .error("`M` has a method `to_text`, but `\"{…}\"` reaches only one written with `operator`: declare it `operator to_text(self: M) -> text` at a_plain_to_text_does_not_drive_formatting:3:41");
}

#[test]
fn operator_next_of_the_wrong_shape() {
    code!("struct C { n: integer }\noperator next(self: C, k: integer) -> integer? { if self.n > k { null } else { 1 } }\nfn test() { }")
        .error("`operator next` has the wrong shape: `operator next(self: T) -> E?`, answering null when the walk is done — a cursor that advances and answers whether it did is a plain `fn next` at operator_next_of_the_wrong_shape:2:49");
}

/// `@FR-Op-Shape` — `next` answers the item and null when the walk is done, so a non-null answer
/// is refused: a `for` over `-> boolean` never ended.
#[test]
fn operator_next_answering_a_non_null_value_is_refused() {
    code!("struct C { n: integer }\noperator next(self: C) -> boolean { self.n += 1; self.n < 3 }\nfn test() { }")
        .error("`operator next` has the wrong shape: `operator next(self: T) -> E?`, answering null when the walk is done — a cursor that advances and answers whether it did is a plain `fn next` at operator_next_answering_a_non_null_value_is_refused:2:36");
}

#[test]
fn a_plain_to_integer_does_not_drive_as() {
    code!("value struct D { ms: integer }\nfn to_integer(self: D) -> integer { self.ms }\nfn test() { d = D { ms: 1 }; i = d as integer; assert(i == 1, \"i\"); }")
        .error("`D` has a method `to_integer`, but `as integer` reaches only one written with `operator`: declare it `operator to_integer(self: D) -> integer` at a_plain_to_integer_does_not_drive_as:3:47");
}

#[test]
fn operator_conversion_named_for_another_type() {
    code!("value struct D { ms: integer }\noperator to_float(self: D) -> integer { self.ms }\nfn test() { }")
        .error("`operator to_float` answers `integer`, whose conversion is `to_integer`: the name after `to_` is the type the conversion answers, in snake case (`to_date_time` answers `DateTime`) at operator_conversion_named_for_another_type:2:40");
}

#[test]
fn operator_conversion_with_a_second_parameter() {
    code!("value struct D { ms: integer }\noperator to_integer(self: D, k: integer) -> integer { self.ms + k }\nfn test() { }")
        .error("`operator to_integer` converts `self` and nothing else: `operator to_integer(self: S) -> integer` at operator_conversion_with_a_second_parameter:2:54");
}

#[test]
fn operator_conversion_between_two_foreign_types() {
    code!("operator to_integer(self: text) -> integer { len(self) }\nfn test() { }")
        .error("`operator to_integer` converts `text` to `integer`, and neither is a type of this package: a conversion is defined with the type it converts from or into at operator_conversion_between_two_foreign_types:1:45");
}

/// @PLN182 P5b — `Divisible`'s `operator divided_by` member is met by a type's `operator
/// divided_by` at the member's signature; a plain method of that name meets nothing, and the
/// refusal says which spelling the interface asks for.
#[test]
fn a_divided_by_member_is_met_by_an_operator_method_only() {
    code!(
        "interface Divisible { operator divided_by(self: Self, divisor: integer) -> integer }
         struct Score { value: integer }
         fn divided_by(self: Score, divisor: integer) -> integer { self.value / divisor ?? 0 }
         fn halve<T: Divisible>(v: T, n: integer) -> integer { v / n ?? 0 }
         fn test() { assert(halve(Score { value: 42 }, 6) == 7, \"h\"); }"
    )
    .error(
        "'Score' does not satisfy interface 'Divisible': `divided_by` is a plain `fn`, and the \
         interface asks for `operator divided_by` at \
         a_divided_by_member_is_met_by_an_operator_method_only:5:59",
    );
}

/// `@FR-Op-Mark` — a plain `minus` that takes OTHER operands says nothing about what `a - b`
/// answers, so the cure leaves the result open rather than borrowing that method's (`time`
/// 0.3.2's `minus(self: DateTime, span: Duration) -> DateTime` read as the answer of `dt - dt`).
#[test]
fn an_unmarked_method_for_other_operands_leaves_the_result_open() {
    code!(
        "value struct D { ms: integer }\nvalue struct U { ms: integer }\nfn minus(self: D, span: U) -> D { D { ms: self.ms - span.ms } }\nfn test() { a = D { ms: 3 }; b = D { ms: 1 }; c = a - b; assert(c.ms == 2, \"m\"); }"
    )
    .error("`D` has a method `minus`, but `-` reaches only one written with `operator`: declare it `operator minus(self: D, other: D) -> …` at an_unmarked_method_for_other_operands_leaves_the_result_open:4:57");
}

/// @C134 — `==` is always structural, for every type at every depth: there is no `operator
/// equals`, and the refusal names the cure — a named method.
#[test]
fn operator_equals_is_refused() {
    code!(
        "value struct D { n: integer }\noperator equals(self: D, other: D) -> boolean { self.n % 10 == other.n % 10 }\nfn test() { }"
    )
    .error("`==` is always structural, for every type: there is no `operator equals` — write a named method (`same_second(self, other)`) and call it at operator_equals_is_refused:2:48");
}

/// @C112 — a local that carries a function's name hides the function, and an author who passes
/// that name where a function is expected meant the function: the refusal says which local
/// hides it and how to reach the function — a lambda around it, `std::` for a standard-library
/// one, and "rename the local" where the position takes no lambda (`par_fold`).  A local whose
/// name matches no function keeps the plain message (the last cell).  Every cure named here
/// compiles and answers the function's value on both backends (checked by hand: 42, `B`).
#[test]
fn a_local_hiding_a_function_is_named_where_the_function_was_expected() {
    code!("fn double(x: integer) -> integer { x * 2 }\nfn apply(f: fn(integer) -> integer, v: integer) -> integer { f(v) }\nfn test() -> integer { double = 7; apply(double, 21) }")
        .error("expected fn(integer) -> integer, got integer on argument 1 of call to apply; `double` here is the local bound on line 3, which hides the function `double` — pass the function as `|x| { double(x) }` at a_local_hiding_a_function_is_named_where_the_function_was_expected:3:42");
    code!("fn show(f: fn(integer) -> text) -> text { f(66) }\nfn test() -> text { chr = 65; show(chr) }")
        .error("expected fn(integer) -> text, got integer on argument 1 of call to show; `chr` here is the local bound on line 2, which hides the function `chr` — pass the function as `|x| { chr(x) }`, or name it `std::chr` at a_local_hiding_a_function_is_named_where_the_function_was_expected:2:36");
    code!("fn double(x: integer) -> integer { x * 2 }\nfn test() { double = 7; v = [1, 2]; w = map(v, double); }")
        .error("map: second argument is not a function: `double` here is the local bound on line 2, which hides the function `double` — pass the function as `|x| { double(x) }` at a_local_hiding_a_function_is_named_where_the_function_was_expected:2:56")
        .warning("Variable w is never read at a_local_hiding_a_function_is_named_where_the_function_was_expected:2:40");
    code!("fn add(a: integer, b: integer) -> integer { a + b }\nfn test() { add = 1; v = [1, 2]; t = par_fold(v, 0, add, 2); }")
        .error("par_fold: third argument is not a function: `add` here is the local bound on line 2, which hides the function `add` — rename the local at a_local_hiding_a_function_is_named_where_the_function_was_expected:2:61")
        .warning("Variable t is never read at a_local_hiding_a_function_is_named_where_the_function_was_expected:2:37");
    code!("type Op = fn(integer) -> integer;\nfn double(x: integer) -> integer { x * 2 }\nfn apply(f: Op?, v: integer) -> integer { v }\nfn test() -> integer { double = 7; apply(double, 21) }")
        .error("expected fn(integer) -> integer?, got integer on argument 1 of call to apply; `double` here is the local bound on line 4, which hides the function `double` — pass the function as `|x| { double(x) }` at a_local_hiding_a_function_is_named_where_the_function_was_expected:4:42")
        .warning("Parameter f is never read at a_local_hiding_a_function_is_named_where_the_function_was_expected:3:42");
    code!("fn apply(f: fn(integer) -> integer, v: integer) -> integer { f(v) }\nfn test() -> integer { nothing = 7; apply(nothing, 21) }")
        .error("expected fn(integer) -> integer, got integer on argument 1 of call to apply at a_local_hiding_a_function_is_named_where_the_function_was_expected:2:43");
}

/// `@FR-M-Sep` (@PLN91 S1.1a, X14) — a comma separates match arms, and after an arm whose body
/// is a block it may be left out, as in Rust: on the enum path and the scalar path alike.
#[test]
fn a_block_bodied_match_arm_needs_no_comma() {
    code!(
        "enum Arm { A { v: integer }, B { w: integer }, C }
fn f(e: Arm) -> integer {
  r = 0;
  match e {
    A { v } => { r = v; }
    B { w } => { r = w; }
    _ => { }
  }
  r
}
fn g(x: integer) -> integer {
  r = 0;
  match x {
    1 => { r = 10; }
    3 => { r = 30; }
    _ => { }
  }
  r
}
fn nested(e: Arm) -> integer {
  r = 0;
  match e {
    A { v } => { r = match v { 3 => 7, _ => 0 }; }
    _ => { }
  }
  r
}"
    )
    .expr("f(A { v: 3 }) * 1000 + g(3) * 10 + nested(A { v: 3 })")
    .result(Value::Int(3307));
}

/// `@FR-M-Sep` — an arm whose body is an expression still needs its comma, also when that
/// expression is a `match` whose own last arm is a block.
#[test]
fn an_expression_bodied_match_arm_still_needs_its_comma() {
    code!(
        "enum Arm { A { v: integer }, B { w: integer }, C }
fn f(e: Arm) -> integer {
  r = 0;
  match e {
    A { v } => r = v
    _ => { }
  }
  r
}"
    )
    .error("the arms of a `match` are separated by a comma — write `,` after this arm at an_expression_bodied_match_arm_still_needs_its_comma:5:21");
    code!(
        "enum Arm { A { v: integer }, B { w: integer }, C }
fn f(e: Arm) -> integer {
  r = 0;
  match e {
    A { v } => r = match v { 3 => { 7 } _ => { 0 } }
    _ => { }
  }
  r
}"
    )
    .error("the arms of a `match` are separated by a comma — write `,` after this arm at an_expression_bodied_match_arm_still_needs_its_comma:5:53");
}

// loft#2312 — `(F-Block)` asks a `;` only of a construct that ends in a VALUE.  A `match`
// statement in a block parsed against void (a loop body here) whose last arm calls a function
// that returns nothing, declared further down, was taken for a value on the first pass — the
// callee's type is not known there yet — and refused with `Expect token ;`.  The value twin
// below keeps its refusal: that one ends in a value.
#[test]
fn a_match_statement_ending_in_a_void_call_below_needs_no_semicolon() {
    code!(
        "enum N2312 { A, B, C }
fn f(n: N2312) -> integer {
  d = 0;
  for _ in 0..1 {
    match n { A => { d = 1; } _ => g(n), }
    d += 100;
  }
  d + 10
}
fn g(n: N2312) { println(\"g {n}\"); }"
    )
    .expr("f(N2312.A) * 1000 + f(N2312.C)")
    .result(Value::Int(111110));
}

#[test]
fn a_match_statement_ending_in_a_value_below_needs_its_semicolon() {
    code!(
        "enum N2312 { A, B, C }
fn f(n: N2312) -> integer {
  d = 0;
  for _ in 0..1 {
    match n { A => { d = 1; } _ => h(n), }
    d += 100;
  }
  d + 10
}
fn h(n: N2312) -> integer { 5 }"
    )
    // `@FR-F-Order`: `h`'s signature is read before any body, so pass 1 meets the value arm and
    // stops the build there, as it does with `h` declared above — no pass 2, no lints after it.
    .error("Expect token ; at a_match_statement_ending_in_a_value_below_needs_its_semicolon:5:43");
}

// loft#2703 — `@FR-F-ParamRef` / `@FR-G-Mono`: a generic `&T` parameter still refuses a
// non-place literal argument and reports a binding clash when two `&T` arguments have distinct
// types or integer widths.
#[test]
fn a_generic_amp_param_refuses_a_literal_argument() {
    code!("fn set_gen<T>(a: &T, b: T) { a = b; }")
        .expr("set_gen(1, 2)")
        .error(
            "Cannot pass a literal or expression to a '&' parameter — assign to a variable first \
             at a_generic_amp_param_refuses_a_literal_argument:4:19",
        );
}

#[test]
fn a_generic_amp_param_clash_names_both_bindings() {
    code!(
        "fn swap_gen<T>(a: &T, b: &T) { tmp = a; a = b; b = tmp; }
fn bad_width() { x: u8 = 1; y = 2; swap_gen(x, y); }"
    )
    .expr("_ = 0")
    .error(
        "`swap_gen` binds T to u8 through `a` and to integer through `b` — a type variable is one \
         type at a call; pass `b` a value of the same type, or give the two parameters a variable \
         each at a_generic_amp_param_clash_names_both_bindings:2:51",
    );
}

// loft#2701 — `@FR-F-Recv`, `@FR-F-ParamRef`, `@FR-F-OneBody`, `@FR-G-Gen`, `@FR-G-Sat`:
// a `self: &T` method on a non-struct or nullable type keeps the `&` place, one-body,
// generic-receiver, and interface-signature refusals.
#[test]
fn a_self_amp_method_refuses_a_literal_receiver() {
    code!("fn inc_int(self: &integer) { self += 1; }")
        .expr("5.inc_int()")
        .error(
            "Cannot pass a literal or expression to a '&' parameter — assign to a variable first \
             at a_self_amp_method_refuses_a_literal_receiver:4:17",
        );
}

#[test]
fn a_self_amp_method_cannot_name_a_type_variable_receiver() {
    code!("fn bad_m<T>(self: &T, x: T) { self = x; }")
        .expr("_ = 0")
        .error(
            "a method's receiver cannot be the type variable T itself — a method is found on the \
             receiver's type, and T is not a type until it is instantiated; write `fn bad_m<T>(x: \
             T)` and call it as `bad_m(x)` at \
             a_self_amp_method_cannot_name_a_type_variable_receiver:1:30",
        );
}

#[test]
fn a_self_amp_method_and_free_function_share_one_body_slot() {
    code!(
        "fn dup_m(self: &integer) { self += 1; }
fn dup_m(x: integer) { assert(x >= 0); }"
    )
    .expr("_ = 0")
    .error(
        "Cannot redefine 'dup_m' (already defined at \
         a_self_amp_method_and_free_function_share_one_body_slot:1:27) — a name has one body per \
         receiver type, and `x.dup_m(…)` and `dup_m(x, …)` would reach different functions; \
         declare it once as a `self` method, which takes both spellings, or rename one at \
         a_self_amp_method_and_free_function_share_one_body_slot:2:23",
    );
}

#[test]
fn interface_satisfaction_distinguishes_amp_self_from_plain_self() {
    code!(
        "interface Reader { fn show_r(self: Self) -> text }
fn show_r(self: &float) -> text { self = 0.0; \"{self}\" }
fn read_it<T: Reader>(x: T) -> text { x.show_r() }"
    )
    .expr("_ = read_it(1.5)")
    .error(
        "'float' does not satisfy interface 'Reader': 'show_r' takes '&float' where the interface \
         declares 'float' at interface_satisfaction_distinguishes_amp_self_from_plain_self:6:21",
    );

    code!(
        "interface Resettable { fn reset_r(self: &Self) }
fn reset_r(self: float) { assert(self > 0.0); }
fn do_reset<T: Resettable>(x: &T) { x.reset_r(); }
fn call_it() { f = 1.5; do_reset(f); }"
    )
    .expr("_ = 0")
    .error(
        "'float' does not satisfy interface 'Resettable': 'reset_r' takes 'float' where the \
         interface declares '&float' at \
         interface_satisfaction_distinguishes_amp_self_from_plain_self:4:36",
    );
}

// loft#2705 — `@FR-N-Join`, `@FR-N-Opt`, `@FR-N-Store`: an enum or struct-enum `match` joining a
// `null` arm with a record, collection, or enum arm widens to `T?`, so storing or returning it
// into a non-null `T` slot emits the `(N-Store)` warning, while a nested enum `match` with a
// `null` arm does not leak `null_literal_arms` into an enclosing non-null `match`.
#[test]
fn an_enum_match_with_a_null_arm_warns_into_a_non_null_slot() {
    code!(
        "enum Col { Red, Green }
enum Subj { SA { k: integer }, SB { k: integer } }
struct Rec { v: integer, s: text }
fn make_rec(c: Col) -> Rec {
  match c { Red => Rec { v: 7, s: \"ok\" }, Green => null }
}
fn make_vec(s: Subj) -> vector<integer> {
  match s { SA { k } => [k], SB { k: _ } => null }
}
fn make_col(c: Col) -> Col {
  match c { Red => Col.Red, Green => null }
}
fn test() {
  r: Rec = match (SB { k: 2 }) { SA { k } => Rec { v: k, s: \"ok\" }, SB { k: _ } => null };
  assert(make_rec(Col.Green) == null && len(make_vec(SB { k: 1 })) == 0 && make_col(Col.Green) == null && r == null, \"\");
}"
    )
    .warning(
        "a nullable `Rec?` is stored into the return value of the non-null type `Rec` — it \
         becomes null there; write `!` when it cannot be null here; handle null with a guard or \
         `match`, or give `?? <value>`; or declare the return value `Rec?` (`?` takes the type's \
         default — only when that default is the answer) at \
         an_enum_match_with_a_null_arm_warns_into_a_non_null_slot:5:3",
    )
    .warning(
        "a nullable `vector<integer>?` is stored into the return value of the non-null type \
         `vector<integer>` — it becomes null there; write `!` when it cannot be null here; handle \
         null with a guard or `match`, or give `?? <value>`; or declare the return value \
         `vector<integer>?` (`?` takes the type's default — only when that default is the answer) \
         at an_enum_match_with_a_null_arm_warns_into_a_non_null_slot:8:3",
    )
    .warning(
        "a nullable `Col?` is stored into the return value of the non-null type `Col` — it \
         becomes null there; write `!` when it cannot be null here; handle null with a guard or \
         `match`, or give `?? <value>`; or declare the return value `Col?` (`?` takes the type's \
         default — only when that default is the answer) at \
         an_enum_match_with_a_null_arm_warns_into_a_non_null_slot:11:3",
    )
    .warning(
        "a nullable `Rec?` is stored into the local `r` of the non-null type `Rec` — it becomes \
         null there; write `!` when it cannot be null here; handle null with a guard or `match`, \
         or give `?? <value>`; or declare the local `r` `Rec?` (`?` takes the type's default — \
         only when that default is the answer) at \
         an_enum_match_with_a_null_arm_warns_into_a_non_null_slot:14:12",
    );
}

#[test]
fn a_nested_enum_match_null_arm_does_not_widen_an_outer_match() {
    code!(
        "enum Col { Red, Green }
fn nested_scalar(k: integer, c: Col) -> integer {
  v = match k {
    0 => {
      m = match c { Red => [1], Green => null };
      m ?? [9]
    }
    _ => [2, 3]
  };
  sum = 0;
  for x in v { sum += x; }
  sum
}
fn nested_tuple(t: (integer, integer), c: Col) -> integer {
  v = match t {
    (0, _) => {
      m = match c { Red => [10], Green => null };
      m ?? [20]
    }
    _ => [30]
  };
  sum = 0;
  for x in v { sum += x; }
  sum
}
fn test() {
  assert(nested_scalar(0, Col.Green) == 9 && nested_tuple((0, 1), Col.Green) == 20, \"\");
}"
    );
}

#[test]
fn b_ref_reshape_1hop_scalar_and_text_place_return_links_are_refused() {
    // loft#2708 — `@FR-B-Ref-Reshape`, `@FR-B-RefType-Return`: `&r.cell_mut(0)` and
    // `&r.label_mut(0)` copy `_plink_N` via `OpVarRef` and must refuse container growth while live.
    code!(
        "struct Row { cells: vector<integer>, labels: vector<text> }
fn cell_mut(self: Row, c: integer) -> &integer { self.cells[c] }
fn label_mut(self: Row, c: integer) -> &text { self.labels[c] }
fn grow_scalar() { r = Row { cells: [10, 20], labels: [] }; p = &r.cell_mut(0); r.cells += [40]; p += 1; }
fn grow_text() { r = Row { cells: [], labels: [\"a\", \"b\"] }; p = &r.label_mut(0); r.labels += [\"c\"]; p += \"!\"; }"
    )
    .error(
        "cannot grow `r` while `p` references a place inside it — a container that outgrows its \
         allocation moves every element, so a write through `p` would no longer reach the element \
         it names. Move it after the last use of `p`, or bind without `&` to work on a copy at \
         b_ref_reshape_1hop_scalar_and_text_place_return_links_are_refused:4:1",
    )
    .error(
        "cannot grow `r` while `p` references a place inside it — a container that outgrows its \
         allocation moves every element, so a write through `p` would no longer reach the element \
         it names. Move it after the last use of `p`, or bind without `&` to work on a copy at \
         b_ref_reshape_1hop_scalar_and_text_place_return_links_are_refused:5:1",
    );
}

#[test]
fn b_ref_reshape_2hop_place_return_chains_and_link_to_link_are_refused() {
    // loft#2708 — `@FR-B-Ref-Reshape`, `@FR-B-RefType-Return`: outer growth, inner scalar growth,
    // inner `OpNewRecord` struct growth with non-zero field offset, inner scalar-field link,
    // 2-hop callee body (`grid_cell`), and link-to-link `p = &b`.  `outer_grow` runs: `p` names
    // an element of `cells`, a record of its own the growth of `g.rows` does not move
    // (`@FR-B-Disturb`, @C189; it reads 11 after five hundred appends on both backends).
    code!(
        "struct Sub { v: integer }
struct Row { pad: integer, tag: integer, cells: vector<integer>, subs: vector<Sub> }
struct Grid { rows: vector<Row>, dummy: vector<Sub>, others: vector<Sub> }
fn row_mut(self: Grid, r: integer) -> &Row { self.rows[r]! }
fn cell_mut(self: Row, c: integer) -> &integer { self.cells[c] }
fn sub_mut(self: Row, c: integer) -> &Sub { self.subs[c]! }
fn tag_mut(self: Row) -> &integer { self.tag }
fn grid_cell(g: Grid, r: integer, c: integer) -> &integer { g.row_mut(r).cell_mut(c) }
fn outer_grow() { g = Grid { rows: [Row { pad: 1, tag: 2, cells: [10], subs: [] }], dummy: [], others: [] }; p = &g.row_mut(0).cell_mut(0); g.rows += [Row { pad: 3, tag: 4, cells: [30], subs: [] }]; p += 1; }
fn inner_grow() { g = Grid { rows: [Row { pad: 1, tag: 2, cells: [10], subs: [] }], dummy: [], others: [] }; p = &g.row_mut(0).cell_mut(0); g.row_mut(0).cells += [30]; p += 1; }
fn inner_rec_grow() { g = Grid { rows: [Row { pad: 1, tag: 2, cells: [], subs: [Sub { v: 10 }] }], dummy: [], others: [] }; p = &g.row_mut(0).sub_mut(0); g.row_mut(0).subs += [Sub { v: 40 }]; p.v += 1; }
fn inner_field_outer_grow() { g = Grid { rows: [Row { pad: 1, tag: 2, cells: [], subs: [] }], dummy: [], others: [] }; p = &g.row_mut(0).tag_mut(); g.rows += [Row { pad: 3, tag: 4, cells: [], subs: [] }]; p += 1; }
fn callee_chain_grow() { g = Grid { rows: [Row { pad: 1, tag: 2, cells: [10], subs: [] }], dummy: [], others: [] }; p = &grid_cell(g, 0, 0); g.row_mut(0).cells += [40]; p += 1; }
fn link_to_link() { r = Row { pad: 1, tag: 2, cells: [10, 20], subs: [] }; b = &r.cells[0]; p = &b; r.cells += [40]; p += 1; }"
    )
    .error(
        "cannot grow `g` while `p` references a place inside it — a container that outgrows its \
         allocation moves every element, so a write through `p` would no longer reach the element \
         it names. Move it after the last use of `p`, or bind without `&` to work on a copy at \
         b_ref_reshape_2hop_place_return_chains_and_link_to_link_are_refused:10:1",
    )
    .error(
        "cannot grow `g` while `p` references a place inside it — a container that outgrows its \
         allocation moves every element, so a write through `p` would no longer reach the element \
         it names. Move it after the last use of `p`, or bind without `&` to work on a copy at \
         b_ref_reshape_2hop_place_return_chains_and_link_to_link_are_refused:11:1",
    )
    .error(
        "cannot grow `g` while `p` references a place inside it — a container that outgrows its \
         allocation moves every element, so a write through `p` would no longer reach the element \
         it names. Move it after the last use of `p`, or bind without `&` to work on a copy at \
         b_ref_reshape_2hop_place_return_chains_and_link_to_link_are_refused:12:1",
    )
    .error(
        "cannot grow `g` while `p` references a place inside it — a container that outgrows its \
         allocation moves every element, so a write through `p` would no longer reach the element \
         it names. Move it after the last use of `p`, or bind without `&` to work on a copy at \
         b_ref_reshape_2hop_place_return_chains_and_link_to_link_are_refused:13:1",
    )
    .error(
        "cannot grow `r` while `p` references a place inside it — a container that outgrows its \
         allocation moves every element, so a write through `p` would no longer reach the element \
         it names. Move it after the last use of `p`, or bind without `&` to work on a copy at \
         b_ref_reshape_2hop_place_return_chains_and_link_to_link_are_refused:14:1",
    );
}

#[test]
fn b_ref_reshape_call_site_place_return_arguments_are_refused() {
    // loft#2708 — `@FR-B-Ref-Reshape`, `@FR-B-RefType-Return`: Producer 2 refuses passing both a
    // container (or 2-hop element container) and a `-> &scalar` / `-> &text` place inside it when
    // the `&` parameter is written (`+=` or `=`) after the callee's growth.
    code!(
        "struct Row { pad: integer, cells: vector<integer>, labels: vector<text> }
struct Grid { rows: vector<Row>, dummy: vector<integer>, others: vector<integer> }
fn row_mut(self: Grid, r: integer) -> &Row { self.rows[r]! }
fn cell_mut(self: Row, c: integer) -> &integer { self.cells[c] }
fn label_mut(self: Row, c: integer) -> &text { self.labels[c] }
fn bump_and_grow(c: &integer, r: Row) { r.cells += [40]; c += 1; }
fn set_after_grow(c: &integer, r: Row) { r.cells += [40]; c = 99; }
fn bump_text_and_grow(s: &text, r: Row) { r.labels += [\"z\"]; s += \"!\"; }
fn t1() { r = Row { pad: 1, cells: [10], labels: [] }; bump_and_grow(r.cell_mut(0), r); }
fn t2() { r = Row { pad: 1, cells: [10], labels: [] }; set_after_grow(r.cell_mut(0), r); }
fn t3() { r = Row { pad: 1, cells: [], labels: [\"a\"] }; bump_text_and_grow(r.label_mut(0), r); }
fn t4() { g = Grid { rows: [Row { pad: 1, cells: [10], labels: [] }], dummy: [], others: [] }; bump_and_grow(g.row_mut(0).cell_mut(0), g.row_mut(0)); }"
    )
    .error(
        "cannot pass both `r` and a reference into it to `bump_and_grow` — `bump_and_grow` grows \
         `r`, and a container that outgrows its allocation moves every element while `c` still \
         references one, so a write through `c` would be lost. Pass the INDEX instead and read the \
         element again after the growth at \
         b_ref_reshape_call_site_place_return_arguments_are_refused:9:1",
    )
    .error(
        "cannot pass both `r` and a reference into it to `set_after_grow` — `set_after_grow` grows \
         `r`, and a container that outgrows its allocation moves every element while `c` still \
         references one, so a write through `c` would be lost. Pass the INDEX instead and read the \
         element again after the growth at \
         b_ref_reshape_call_site_place_return_arguments_are_refused:10:1",
    )
    .error(
        "cannot pass both `r` and a reference into it to `bump_text_and_grow` — \
         `bump_text_and_grow` grows `r`, and a container that outgrows its allocation moves every \
         element while `s` still references one, so a write through `s` would be lost. Pass the \
         INDEX instead and read the element again after the growth at \
         b_ref_reshape_call_site_place_return_arguments_are_refused:11:1",
    )
    .error(
        "cannot pass both `g` and a reference into it to `bump_and_grow` — `bump_and_grow` grows \
         `r`, and a container that outgrows its allocation moves every element while `c` still \
         references one, so a write through `c` would be lost. Pass the INDEX instead and read the \
         element again after the growth at \
         b_ref_reshape_call_site_place_return_arguments_are_refused:12:1",
    );
}

/// loft#2707 — `@FR-B-RefType-Return`, `@FR-Const-Value`: whole-value `=` and compound `+=` on a
/// `-> const &vector<T>` or `-> const &keyed` collection place return are refused.
#[test]
fn const_collection_place_return_assign_and_append_are_refused() {
    code!(
        "struct Entry { key: text, val: integer }
struct Boxed { vec: vector<integer>, by_hash: hash<Entry[key]> }
fn vec_ro(self: const Boxed) -> const &vector<integer> { self.vec }
fn hash_ro(self: const Boxed) -> const &hash<Entry[key]> { self.by_hash }
fn t() {
  b = Boxed { vec: [1, 2], by_hash: [Entry { key: \"a\", val: 1 }] };
  b.vec_ro() = [7, 8];
  b.vec_ro() += [9];
  b.hash_ro() = [Entry { key: \"x\", val: 2 }];
  b.hash_ro() += [Entry { key: \"y\", val: 3 }];
}"
    )
    .error(
        "Cannot modify place returned by 'vec_ro': it is declared `-> const &…` \
         at const_collection_place_return_assign_and_append_are_refused:7:17",
    )
    .error(
        "Cannot modify place returned by 'vec_ro': it is declared `-> const &…` \
         at const_collection_place_return_assign_and_append_are_refused:8:18",
    )
    .error(
        "Cannot modify place returned by 'hash_ro': it is declared `-> const &…` \
         at const_collection_place_return_assign_and_append_are_refused:9:18",
    )
    .error(
        "Cannot modify place returned by 'hash_ro': it is declared `-> const &…` \
         at const_collection_place_return_assign_and_append_are_refused:10:19",
    );
}

/// `@C174` — loft declines syntax and AST macros (`macro_rules!`, procedural macros, `#[derive]`):
/// the lexer defines no macro or `derive` keywords, and attribute/macro-rule headers are rejected
/// at parse time.
#[test]
fn c174_macro_and_derive_syntax_are_not_part_of_loft() {
    // None of `macro`, `macro_rules`, `derive`, or `proc_macro` is a reserved keyword, so each
    // binds as an ordinary local identifier; adding any to `KEYWORDS` breaks this parse.
    code!(
        "fn test() {\n  \
           macro = 1;\n  \
           macro_rules = 2;\n  \
           derive = 3;\n  \
           proc_macro = 4;\n  \
           assert_eq(macro + macro_rules + derive + proc_macro, 10, \"ordinary identifiers\");\n\
         }"
    );
    code!(
        "#[derive(Debug)]\n\
         struct S { x: integer }\n\
         fn test() { }"
    )
    .error(
        "Unknown file directive '#' (expected '#cwd', '#link', '#package' or '#width') at \
         c174_macro_and_derive_syntax_are_not_part_of_loft:1:3",
    )
    .error("Syntax error: unexpected '[' at c174_macro_and_derive_syntax_are_not_part_of_loft:1:3");
}

/// `@C213` — a loop has no `else` arm: `else` after a `for` or a `while` is refused by the rule
/// for a statement that writes no place (`@FR-H-Write-Else`), and each thing the arm is used for
/// has a spelling — a search is a function answering `T?` read through `??`, a test for "nothing
/// matched" is a function whose last value is the answer, and a retry that gives up is a flag.
#[test]
fn c213_a_loop_takes_no_else_arm() {
    code!(
        "fn test() {\n  \
           s = 0;\n  \
           for x in [1, 2, 3] { s += x; } else { s = -1; };\n  \
           assert(s == 6, \"s {s}\");\n\
         }"
    )
    .error(
        "`else` after a statement belongs to a store — `place = value else { … }` runs when the \
         write did not take; this statement writes no place at \
         c213_a_loop_takes_no_else_arm:3:38",
    );
    code!(
        "fn test() {\n  \
           i = 0;\n  \
           while i < 3 { i += 1; } else { i = -1; };\n  \
           assert(i == 3, \"i {i}\");\n\
         }"
    )
    .error(
        "`else` after a statement belongs to a store — `place = value else { … }` runs when the \
         write did not take; this statement writes no place at \
         c213_a_loop_takes_no_else_arm:3:31",
    );
    // The three uses of the arm, in the spellings loft has.
    code!(
        "struct User { name: text, age: integer }\n\
         fn first_adult(v: vector<User>) -> User? {\n  \
           for u in v { if u.age >= 18 { return u; } }\n  \
           null\n\
         }\n\
         fn is_prime(n: integer) -> boolean {\n  \
           if n < 2 { return false; }\n  \
           for d in 2..n { if d * d > n { break; } if n % d == 0 { return false; } }\n  \
           true\n\
         }\n\
         fn attempt(i: integer) -> boolean { i == 2 }\n\
         fn test() {\n  \
           kids = [User { name: \"ann\", age: 9 }, User { name: \"bob\", age: 12 }];\n  \
           mixed = [User { name: \"ann\", age: 9 }, User { name: \"cy\", age: 30 }];\n  \
           nobody = User { name: \"nobody\", age: 0 };\n  \
           a = (first_adult(kids) ?? nobody).name;\n  \
           b = (first_adult(mixed) ?? nobody).name;\n  \
           assert(a == \"nobody\" and b == \"cy\", \"a search that can miss: {a} {b}\");\n  \
           assert(is_prime(97) and !is_prime(91) and !is_prime(1), \"nothing divided it\");\n  \
           ok = false;\n  \
           tries = 0;\n  \
           for i in 0..5 { tries += 1; if attempt(i) { ok = true; break; } }\n  \
           assert(ok and tries == 3, \"a retry that can give up: {ok} {tries}\");\n\
         }"
    );
}

/// `@FR-C-Var`, loft#2441 — a field the variants lay out at different offsets reads through the
/// tag-switching getter, which names no single place: a `&` link to it is refused as a write
/// is, for that reason, never as "a temporary".  A field one variant declares IS a place and
/// links (suite `B-Ref-Lvalue/a-field-of-a-variant-not-proven-held-is-a-place-a-link-names`).
#[test]
fn a_link_to_a_field_at_different_offsets_names_the_offsets() {
    code!(
        "enum Odd { KA { n: integer, s: text }, KB { m: integer, n: integer } }
fn test() { o: Odd = KB { m: 1, n: 2 }; x = &o.n; x = 9; }"
    )
    .error(
        "this field sits at a different offset in each variant that declares it, so a `&` link \
         through the enum cannot name one place — declare it FIRST in every variant, so they lay \
         it out at one offset, or link it where the variant is known (`if e is V { x = &e.f; … }`) \
         at a_link_to_a_field_at_different_offsets_names_the_offsets:2:50",
    );
}

// `@FR-H-Drop` — a value whose type runs an `operator drop` hook is read by that hook when the next
// write displaces it or its scope ends, so a write to it is never a dead assignment: deleting
// `x = make(7)` or a block's `p = make(1)` deletes a hook's run (a graphics pass held for its
// begin and end is this shape).  A plain local keeps the warning.
#[test]
fn a_droppable_write_is_never_a_dead_assignment() {
    code!(
        "struct D { n: integer }\noperator drop(self: D) { print(\"d{self.n} \"); }\nfn make(n: integer) -> D { D { n: n } }\nfn test() {\n  x = make(7);\n  x = make(8);\n  { p = make(1); }\n  { p = make(2); }\n  y = 1;\n  y = 2;\n  assert(y == 2 && x.n == 8);\n}"
    )
    .warning("Dead assignment — 'y' is overwritten before being read at a_droppable_write_is_never_a_dead_assignment:9:9");
}

// `@FR-M-Sep`, loft#3596 — a `match` whose arm ends at a stray `]` or `)` stops there: the arm
// loop asks that each arm took a token, whatever the subject is.  Read again at the same token,
// the arm kept one finding more per round, until the memory was gone.
#[test]
fn a_stray_bracket_after_an_arm_ends_the_match() {
    for body in [
        "match n { A => 1 ] }",
        "match n { 1 => 1 ) }",
        "n = 3; match n { 1 => 1 ] }",
        "n = 3; match n { 1 => 1, ] => 2 }",
        "v = [1]; match v { [a] => a ] }",
        "t = (1, 2); match t { (a, 2) => a ] }",
        "s = S { a: 1 }; match s { S { a } => a ] }",
        "e = B; match e { B => 1 ] }",
    ] {
        let source =
            format!("struct S {{ a: integer }}\nenum E {{ A, B }}\nfn test() {{\n  {body}\n}}\n");
        let mut p = loft::parser::Parser::new();
        p.parse_dir("default", true, false).expect("stdlib");
        p.parse_str(&source, "stray", false);
        assert!(
            p.diagnostics.level() >= loft::diagnostics::Level::Error,
            "{body}"
        );
        assert!(
            p.diagnostics.lines().len() < 20,
            "{body}: {}",
            p.diagnostics.lines().len()
        );
    }
}

// `@FR-N-List` — a list of only `null` that no place gives a type has no element type, and the
// refusal says so, also where a later append would name one: the list would hold that type's
// own value for the `null`.
#[test]
fn a_list_of_only_null_asks_for_its_type() {
    let refusal = "a list of only `null` has no element type — write the type where it goes, as \
                   in `x: vector<integer?> = [null]`";
    code!("fn test() { x = [null]; x += [3]; assert(x[1]! == 3); }")
        .error(&format!(
            "{refusal} at a_list_of_only_null_asks_for_its_type:1:23"
        ))
        .warning(
            "`null` is stored into element 0 of this vector literal of the non-null scalar type \
         `integer` — the slot holds null; declare it `integer?` to make that explicit at \
         a_list_of_only_null_asks_for_its_type:1:18",
        );
}
