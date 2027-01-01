// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! What the `match` parts share: the arm, slice and pattern records they pass along, how a chain of
//! arms is built and typed, and the check on what a guard may change.

use super::match_cover::{Cover, StructRow};
use super::{Level, Parser, Type, Value, diagnostic_format, v_block, v_if};
use crate::lexer::Position;

/// @PLN35 — what a `( … )` group in a slice pattern desugars to, decided by ONE lexical
/// look-ahead (`peek_group_kind`).  A single peek (never two sequential save/reverts over the
/// same region — those corrupt the lexer's replay buffer) keeps the scan minimal and the
/// downstream diagnostic columns stable.
#[derive(PartialEq, Clone, Copy)]
pub(super) enum SliceGroupKind {
    /// A single-element alternation `(A | B)` or a bare group — handled by the fall-through
    /// (`parse_slice_alternation_element`); the peek stops early so it does not over-scan.
    Other,
    /// A multi-element sequence alternation `(A B | C)` (Phase 4.3) or an optional `(a)?`
    /// (Phase 5, a degenerate `(a | ε)`) — `parse_multi_element_alternation`.
    Alt,
    /// A repetition `( [name:] V )*` / `…+` (Phase 6) — `parse_slice_repetition`.
    Repetition,
}

/// @PLN35 Phase 6.2 — how a repetition separator `( … )` matches: a variant TAG `(Comma)` or a
/// LEXEME literal `(",")` (a `#lexeme`/scalar equality, so a comma-separated token grammar reads
/// `(arg)*(",")` instead of needing a dedicated separator variant).
pub(super) enum SepSpec {
    Variant(i32),
    Lexeme(Value, Type),
}

/// `@FR-P-Rule` — a sub-rule group `(name: rule)` with its quantifier (`*`, `+`, `?`).
pub(super) struct SubruleGroup {
    pub(super) name: String,
    pub(super) fn_nr: u32,
    pub(super) ret_tp: Type,
    pub(super) quant: char,
}

/// A plain struct's arm behind its name (`S { … } | … =>`), as its reader is handed it.
pub(super) struct StructArmHead<'a> {
    pub(super) e_nr: u32,
    pub(super) subject: &'a Value,
    /// The test of the `null` among the arm's alternatives, where it lists one.
    pub(super) absent: Option<Value>,
    /// The alternatives stand in parentheses, whose `)` is still to read.
    pub(super) grouped: bool,
    /// Where the arm starts; `None` behind an arm that took every value, which is reported apart.
    pub(super) at: Option<&'a Position>,
}

/// What the unguarded arms of a match over an enum or a record take so far.
#[derive(Default)]
pub(super) struct TakenRecords {
    /// The fields of each pattern over a plain struct.
    pub(super) rows: Vec<StructRow>,
    pub(super) covers: Vec<Cover>,
    /// Did a pattern over a plain struct stand beside a `null`?
    pub(super) null: bool,
}

/// Collected match arm data for enum/struct-enum match expressions.
pub(super) struct EnumArm {
    /// Discriminants for this arm — Vec allows or-patterns (multiple variants per arm).
    pub(super) discs: Vec<i32>,
    pub(super) code: Value,
    pub(super) tp: Type,
    pub(super) guard: Option<Value>,
    pub(super) bindings: Vec<Value>,
    /// The arm's test, when it is not a discriminant comparison.  A `null` arm over a
    /// nullable HEAP subject is the case: absence there is the store-pointer sentinel, not
    /// a discriminant, so the arm asks `OpRefIsNull` and `discs` says nothing about it
    /// (`@FR-L-Null-Which` — a local, a parameter and a return spell `S?` as the pointer).
    /// `None` keeps the ordinary discriminant chain.
    pub(super) cond: Option<Value>,
}

/// Where a group stands in its slice pattern, for `Parser::bind_alternation_group` (@C161).
#[derive(Clone, Copy)]
pub(super) struct AltSpan {
    pub(super) head_len: i32,
    pub(super) optional: bool,
}

/// The subject a vector match's slice patterns read: its held copy `v`, its element type and
/// size, and the variable its element views borrow from.
#[derive(Clone, Copy)]
pub(super) struct SliceSubject<'a> {
    pub(super) v: u16,
    pub(super) elm_tp: &'a Type,
    pub(super) elm_size: &'a Value,
    pub(super) borrow_src: u16,
}

/// `(M-Total)`'s vector clause — what one slice pattern covers: the lengths it admits (`min`
/// alone when `exact`, every length from `min` otherwise) and whether its element patterns
/// are total (bare names, `_`, a type capture), so the arm set can be asked whether it covers
/// every length.  `None` from the reader where a predictive dispatch, a sub-rule or a cursor
/// built the arm: those are not length-shaped.
#[derive(Clone, Copy, Debug)]
pub(super) struct SliceShape {
    pub(super) min: i32,
    pub(super) exact: bool,
    pub(super) total: bool,
}

/// Do these arms cover every length a vector can have?  An exact arm covers its length, a
/// rest arm every length from its minimum, and an arm counts only with total element patterns
/// and no guard (`total(pat if cond) = false`), wherever it stands: an arm after the cover is
/// at most unreachable (P7-D5).  The fallback is `false`: an arm set this cannot read keeps
/// today's refusal, which names its cure.
pub(super) fn slice_arms_cover_every_length(arms: &[(Option<SliceShape>, bool)]) -> bool {
    let total: Vec<&SliceShape> = arms
        .iter()
        .filter(|(_, guarded)| !guarded)
        .filter_map(|(shape, _)| shape.as_ref())
        .filter(|shape| shape.total)
        .collect();
    let Some(open_from) = total.iter().filter(|s| !s.exact).map(|s| s.min).min() else {
        return false;
    };
    (0..open_from).all(|n| total.iter().any(|s| s.exact && s.min == n))
}

/// One arm of a vector or tuple `match`, collected before the if-chain is assembled.
///
/// `guard` stays SEPARATE from `cond` instead of being ANDed into it, because the arm's
/// captures are assigned by `bindings` and a guard that reads a capture has to see it
/// already assigned (`@FR-P-Guard`: the guard is evaluated under the pattern's bindings).
/// ANDing the two ran the guard against unassigned variables, so `(n, _, true) if n > 10`
/// compared `0 > 10` and the arm silently did not match.
pub(super) struct PatternArm {
    /// The pattern test — a length check, element literals, or `None` for a total pattern.
    pub(super) cond: Option<Value>,
    pub(super) guard: Option<Value>,
    /// Assignments for this arm's captures.  Non-empty only when `guard` is `Some`;
    /// without a guard they are already folded into `code`, keeping the emitted IR of
    /// every existing match byte-identical.
    pub(super) bindings: Vec<Value>,
    pub(super) code: Value,
}

/// Put `typed_null` where [`arm_body_is_null`] found the null, in place.
///
/// A block keeps its block — only its LAST operator is replaced, and its result type is
/// restated, so the arm still delivers through the same slot the merge reads.
pub(super) fn set_arm_null_typed(code: &mut Value, typed_null: &Value, result_type: &Type) {
    match code {
        Value::Block(bl) => {
            let last = bl.operators.len() - 1;
            if matches!(bl.operators[last], Value::Block(_)) {
                set_arm_null_typed(&mut bl.operators[last], typed_null, result_type);
            } else {
                bl.operators[last] = typed_null.clone();
            }
            bl.result = result_type.clone();
        }
        other => *other = typed_null.clone(),
    }
}

/// One guarded arm of a `match` chain — `pat if guard => body`, whose pattern test is `cmp` and
/// whose captures are `bindings` — falling to `rest`, the chain of every later arm.
///
/// `@FR-M-Once`: the guard is part of its arm's condition, `cmp && { bindings; guard }`, so
/// `rest` is placed ONCE and a failed guard reaches it as the ordinary fall-through
/// (`@FR-P-Guard`).  The bindings still run once, only after `cmp` holds, and before the guard
/// reads them — a slice arm's `..name` materialisation and a PEG cursor advance cannot run
/// twice.  `LOFT_NO_GUARD_ARM=1` (`keys::guard_arm_enabled`) builds the copying shape instead,
/// `if cmp { bindings; if guard { body } else rest } else rest`, whose copies compound per
/// guard; it answers the same values, so it is the bisect switch and nothing more.
pub(super) fn guarded_arm(
    cmp: Value,
    bindings: Vec<Value>,
    guard: Value,
    body: Value,
    rest: Value,
    tp: &Type,
) -> Value {
    if !crate::keys::guard_arm_enabled() {
        let guarded = v_if(guard, body, rest.clone());
        let inner = if bindings.is_empty() {
            guarded
        } else {
            let mut stmts = bindings;
            stmts.push(guarded);
            v_block(stmts, tp.clone(), "match_arm")
        };
        return v_if(cmp, inner, rest);
    }
    let condition = if bindings.is_empty() {
        guard
    } else {
        let mut stmts = bindings;
        stmts.push(guard);
        v_block(stmts, Type::Boolean, "match_guard")
    };
    v_if(v_if(cmp, condition, Value::Boolean(false)), body, rest)
}

/// Assemble collected [`PatternArm`]s into the match's if-chain, last arm first.
///
/// A guarded arm with a pattern test is [`guarded_arm`]'s, as in the enum and scalar chains; a
/// guarded arm with none (a bare binding or `_`) is `{ <bindings>; if <guard> { <body> } else
/// { <rest> } }`, which places the rest once already.
pub(super) fn chain_pattern_arms(
    arms: Vec<PatternArm>,
    fallback: Value,
    result_type: &Type,
) -> Value {
    // The fn-ref widening `build_scalar_chain` does for a scalar subject, for the
    // pattern subject: an enum arm yielding a non-capturing lambda is the same bare
    // eight-byte d_nr meeting the same twenty-byte join (loft#1469).  The fallback is
    // widened too — it is the value every un-matched subject delivers.
    let mut chain = fallback;
    crate::parser::widen_bare_fn_ref(&mut chain, result_type);
    for mut arm in arms.into_iter().rev() {
        crate::parser::widen_bare_fn_ref(&mut arm.code, result_type);
        let Some(guard) = arm.guard else {
            chain = match arm.cond {
                Some(cond) => v_if(cond, arm.code, chain),
                None => arm.code,
            };
            continue;
        };
        chain = if let Some(cond) = arm.cond {
            guarded_arm(cond, arm.bindings, guard, arm.code, chain, result_type)
        } else {
            let guarded = v_if(guard, arm.code, chain);
            if arm.bindings.is_empty() {
                guarded
            } else {
                let mut stmts = arm.bindings;
                stmts.push(guarded);
                v_block(stmts, result_type.clone(), "match_arm")
            }
        };
    }
    chain
}

/// Match-arm type unification — strip `Type::RefVar(…)` wrappers before
/// delegating to `Type::is_same`.  Struct-enum pattern bindings yield a
/// `&T` borrow (e.g. `JString { value } => value` has type `&text`), while
/// sibling arms commonly return an owned `T` (`_ => ""`).  Requiring the
/// owned/borrow distinction to match exactly makes the straightforward
/// null-on-mismatch extractor pattern a compile error for no semantic
/// gain — the caller reads the value regardless of ownership.
pub(super) fn match_arm_types_unify(a: &Type, b: &Type) -> bool {
    let strip = |t: &Type| -> Type {
        match t {
            Type::RefVar(inner) => (**inner).clone(),
            _ => t.clone(),
        }
    };
    strip(a).is_same(&strip(b))
}

/// `@FR-P-IterBound`'s `max_lookahead`: how many elements a `match` over an iterator may pull
/// before it stops with a defined error (loft#1678).  `LOFT_MAX_LOOKAHEAD` overrides the default
/// of one million; `0` removes the bound.  Read at compile time, so both backends bake the same
/// constant into the pull loop.
pub(super) fn max_lookahead() -> i32 {
    static LIMIT: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        std::env::var("LOFT_MAX_LOOKAHEAD")
            .ok()
            .and_then(|v| v.trim().parse::<i32>().ok())
            .filter(|v| *v >= 0)
            .unwrap_or(1_000_000)
    })
}

/// `@FR-M-Fixed` — one guard of a `match`, recorded on pass 2 and judged once every body is
/// final: whether it can write the subject depends on what its callees write, and a callee
/// defined after the match has only its pass-1 body while the match is parsed.
pub(crate) struct GuardCheck {
    def_nr: u32,
    guard: Value,
    root: u16,
    at: crate::lexer::Position,
}

impl Parser {
    /// The variable at the root of `subject` when the subject is a PLACE — a variable, or a
    /// field or element read of one — else `u16::MAX`: a computed subject is held in a
    /// temporary, which no guard can name.
    pub(super) fn subject_place_root(&self, subject: &Value) -> u16 {
        match subject.unspan() {
            Value::Var(v) => *v,
            Value::Call(d, args)
                if !args.is_empty()
                    && (*d as usize) < self.data.definitions.len()
                    && (self.data.def(*d).name().starts_with("OpGet")
                        || crate::use_analysis::is_projection_op(&self.data, *d)) =>
            {
                self.subject_place_root(&args[0])
            }
            _ => u16::MAX,
        }
    }

    /// Record guard `guard` of the enclosing match, parsed at `at`, for `check_match_guards`.
    pub(super) fn record_guard(&mut self, guard: &Value, at: crate::lexer::Position) {
        if self.first_pass || self.match_subject_root == u16::MAX {
            return;
        }
        self.guard_checks.push(GuardCheck {
            def_nr: self.context,
            guard: guard.clone(),
            root: self.match_subject_root,
            at,
        });
    }

    /// `@FR-M-Fixed` — refuse every recorded guard that can write its match's subject: one
    /// that writes the subject's root variable, or a view whose dependencies lead to it
    /// (`find_written_vars`, the one home of which variables a piece of code writes — a `Set`,
    /// a `&` argument, a write operator's target, a callee that writes the parameter).
    pub(crate) fn check_match_guards(&mut self) {
        let checks = std::mem::take(&mut self.guard_checks);
        let mut cache = crate::fxhash::FxHashMap::default();
        for g in checks {
            if (g.def_nr as usize) >= self.data.definitions.len() {
                continue;
            }
            let vars = self.data.body(g.def_nr).variables();
            let mut written = crate::fxhash::FxHashSet::default();
            crate::parser::find_written_vars(&g.guard, &self.data, vars, &mut written, &mut cache);
            // A closure the guard calls writes the captures it writes through (`@FR-L-CapWrite`):
            // the write sits in the lambda's body, so the guard's own walk does not see it.
            // Asked of every closure the called variable is given in this function.
            let body = self.data.body(g.def_nr).code();
            for f in fn_values_called(&g.guard) {
                for rhs in values_assigned(body, f) {
                    written.extend(crate::use_analysis::closure_written_captures(
                        rhs, &self.data,
                    ));
                }
            }
            // Every name of one place: a write by a link (a stack link to a plain value has no
            // dependency on its type to follow) is a write of what it links to (P6-E1's
            // `same_place_names`, P7's f02).
            let reaches_root = |w: u16| {
                let mut seen = vec![w];
                let mut at = 0;
                while at < seen.len() {
                    if seen[at] == g.root {
                        return true;
                    }
                    for d in vars.tp(seen[at]).depend() {
                        if !seen.contains(&d) {
                            seen.push(d);
                        }
                    }
                    for d in vars.same_place_names(seen[at]) {
                        if !seen.contains(&d) {
                            seen.push(d);
                        }
                    }
                    at += 1;
                }
                false
            };
            if written.iter().any(|&w| reaches_root(w)) {
                let name = vars.name(g.root).to_string();
                diagnostic_at!(
                    self.lexer,
                    &g.at,
                    Level::Error,
                    "a match guard cannot change '{name}', the value being matched: the arms \
                     after it would test something else.  Change '{name}' in the arm's body, \
                     after the tests, or match on a copy"
                );
            }
        }
    }
}

/// The fn-value variables `code` calls (`f(…)` through a `CallRef`).
fn fn_values_called(code: &Value) -> Vec<u16> {
    let mut out = Vec::new();
    code.walk(&mut |n| {
        if let Value::CallRef(f, _) = n
            && !out.contains(f)
        {
            out.push(*f);
        }
    });
    out
}

/// Every value `body` assigns to `v` (`Set(v, rhs)`), in order.
pub(super) fn values_assigned(body: &Value, v: u16) -> Vec<&Value> {
    let mut out = Vec::new();
    collect_assigned(body, v, &mut out);
    out
}

fn collect_assigned<'a>(code: &'a Value, v: u16, out: &mut Vec<&'a Value>) {
    if let Value::Set(x, rhs) = code
        && *x == v
    {
        out.push(rhs);
    }
    code.for_each_child(&mut |c| collect_assigned(c, v, out));
}

/// `LOFT_NO_MATCH_SUBJ_BORROWS=1` (STORE_RECORDS.md § The checks): a `match` subject temp
/// keeps pass 1's dep-less type and owns the store its subject borrows — the re-free the store
/// records must then report.
pub(super) fn match_subject_borrows_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var("LOFT_NO_MATCH_SUBJ_BORROWS").is_ok_and(|v| v != "0"))
}

/// `LOFT_ARM_FREES_VIEW_DEPS=1` (STORE_RECORDS.md § The checks): a branch arm delivering a
/// vector local into the return buffer frees every dep of that local, a view's included — the
/// re-free the store records must then report.
pub(super) fn arm_frees_view_deps() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("LOFT_ARM_FREES_VIEW_DEPS").is_ok_and(|v| v != "0"))
}
