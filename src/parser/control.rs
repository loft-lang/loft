// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! Control flow: blocks and their statements, loops and `parallel`, and the queries on a branch
//! every part shares.  Each other subject is a sibling part.
//!
//! - Branches: `if_expr` (`if` and the null tests a branch reads), `arm_join` (the type a branch's
//!   arms join to), `condition_facts` (what a condition proves and where it holds).
//! - `match`: `match_expr` (the expression, its arms and their bodies), `match_arms` (the records
//!   and the guard check its parts share), `match_captures`, `match_repetition`, `match_fields`
//!   and `match_sequences`.
//! - What a body returns: `block_result` (the tail against the expected type), `place_return`
//!   (`-> &T`), `return_promotion` (`return`, and what a returned local becomes),
//!   `return_delivery` (a vector or record into the caller's buffer), `return_collapse` (a local
//!   that is the buffer), `return_copy` (when the value must be a copy), and one part for each
//!   kind of value: `vector_return`, `text_return`, `tuple_return`, `generic_return`.
//! - Calls: `call_forms`, `method_calls`, `parallel` (`parallel { … }` and its capture checks)
//!   and `type_intrinsics` (`sizeof`, `type_name`, `type_of`).

use super::{DefType, Level, LexItem, Parser, Type, Value, diagnostic_format, v_block, v_set};
use crate::data::Deps;
use crate::data::IntegerSpec;
use crate::variables::VarName;

/// Why an enclosing-scope capture inside a `parallel {}` arm is rejected.
/// See `parse_parallel` — each arm runs in an isolated worker (read-only heap
/// clone + private stack), so only *reading* an enclosing local is sound.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum ParViolation {
    /// Capturing a function parameter (read or write) — SIGSEGVs at teardown.
    Param,
    /// Writing or mutating an enclosing local — write is silently dropped
    /// (scalar/text) or crashes on the read-only store clone (heap).
    Mutation,
    /// Calling or handing on a closure made outside the arm that writes this enclosing
    /// local (the closure local's number) — the same write, made through the closure.
    ClosureWrite(u16),
}

/// True for the IR ops that MUTATE their host — the var reachable from the
/// op's `args[0]` spine.  `Set(v, _)` is handled separately (the target var is
/// the node's first field); these are the in-place / element / field forms that
/// hide the host inside a read-projection chain.  (See the plan-57 capture
/// investigation for the exhaustive shape list.)
pub(super) fn is_mutating_op(name: &str) -> bool {
    matches!(
        name,
        "OpSetInt"
            | "OpSetByte"
            | "OpSetShort"
            | "OpSetInt4"
            | "OpSetFloat"
            | "OpSetSingle"
            | "OpSetEnum"
            | "OpSetCharacter"
            | "OpSetText"
            | "OpSetKeyed"
            | "OpReplaceKeyed"
            | "OpClearKeyed"
            | "OpAppendVector"
            | "OpClearVector"
            | "OpNewRecord"
            | "OpFinishRecord"
            | "OpCopyRecord"
    )
        // @PLN157 § V-m — the fused scalar appends.
        || super::FUSED_PUSH_OPS.contains(&name)
}

/// A7.1: walk a body-tail expression and report whether it ends in
/// a literal `Value::Tuple(...)` at any reachable tail position.  Used
/// by `block_result` to decide whether the synthetic-struct rewrite
/// should fire.  Mirrors the recursion shape of
/// `rewrite_tail_tuple_with_work_ref` so the gate and the rewrite stay
/// in sync.
pub(super) fn tail_has_tuple_leaf(value: &Value, vars: &crate::variables::Function) -> bool {
    match value.tail() {
        Value::Tuple(_) => true,
        // loft#821 — the same stack tuple after something stashed it in a local: the `??`
        // lowering binds its subject to `__ncc_N`, so `v[i] ?? (0, "none")` reaches here as
        // a Var on one arm and a literal on the other.  Both are elements on the stack and
        // both need boxing; recognising only the literal left the two arms disagreeing at
        // the join — a DbRef on one side, three floats on the other.
        Value::Var(v) => matches!(vars.tp(*v).base(), Type::Tuple(_)),
        Value::If(_, then_branch, else_branch) => {
            tail_has_tuple_leaf(then_branch, vars) || tail_has_tuple_leaf(else_branch, vars)
        }
        _ => false,
    }
}

/// Check if the last meaningful expression in a block is divergent.
pub(super) fn is_block_divergent(ops: &[Value]) -> bool {
    ops.iter()
        .rev()
        .any(|v| matches!(v, Value::Return(_) | Value::Break(_) | Value::Continue(_)))
}

/// Is `v` a call of a builtin that HALTS — `exit` or `panic`, the defaults `??` already reads
/// as never returning (`operators.rs`, `(C-Never)`, `@FR-F-Exit`, @C208)?  One list for both readers,
/// so a guard and a coalesce cannot disagree about which calls end the program.
pub(crate) fn is_halt_call(data: &crate::data::Data, v: &Value) -> bool {
    matches!(v.unspan(), Value::Call(d, _) if matches!(data.def(*d).name(), "n_exit" | "n_panic"))
}

/// `@FR-C-Never` — does `code` END in a halt: the halt call itself, or a block whose last
/// operator does.  Such a value never arrives, so it fits wherever a value is wanted.
pub(crate) fn ends_in_halt(data: &crate::data::Data, code: &Value) -> bool {
    match code.unspan() {
        Value::Block(bl) => bl.operators.last().is_some_and(|o| ends_in_halt(data, o)),
        other => is_halt_call(data, other),
    }
}

/// Give a value that ends in a halt ([`ends_in_halt`]) the value of type `tp` after the halt,
/// which no run reaches: the halt stays a statement, and every emitter types the result.
pub(super) fn give_halt_a_value(code: &mut Value, value: Value, tp: &Type) {
    if let Value::Block(bl) = code {
        bl.operators.push(value);
        bl.result = tp.clone();
    } else {
        let halt = std::mem::replace(code, Value::Null);
        *code = v_block(vec![halt, value], tp.clone(), "halt");
    }
}

/// Does `ops` reach its last operator only past a halt — the value behind it is never read?
/// A halt is the halting call, and its other spelling, a `return`, `break` or `continue`
/// statement of this block: a value `if` whose arm returns gets its sibling's null pushed behind
/// the `return` (`@FR-C-Never`), and counted as an arm that yields null it made the join `τ?`
/// (loft#2682).
pub(super) fn behind_a_halt(data: &crate::data::Data, ops: &[Value]) -> bool {
    ops.len() > 1
        && ops[..ops.len() - 1].iter().any(|o| {
            is_halt_call(data, o)
                || matches!(
                    o.unspan(),
                    Value::Return(_) | Value::Break(_) | Value::Continue(_)
                )
        })
}

/// `@FR-N-Guard` — can the body of a guard clause NOT fall through: it ends in `return`,
/// `break` or `continue`, or in a halt ([`is_halt_call`]).  Only the guard's narrowing asks
/// this; a block's TAIL conversion keeps asking [`is_block_divergent`], where a halt still
/// has a tail of its own.
pub(super) fn guard_cannot_fall_through(data: &crate::data::Data, ops: &[Value]) -> bool {
    is_block_divergent(ops) || ops.iter().any(|v| is_halt_call(data, v))
}

/// Is this arm or branch body a `null` — written bare (`0 => null`) or as a BLOCK
/// (`0 => { null }`)?
///
/// A branch-merge slot must carry the result type's typed null
/// sentinel, never a bare `Value::Null`, which pushes nothing where the merge reads a
/// 12-byte `DbRef`.  The repair then has to RECOGNISE a null arm, and the block spelling is
/// the half that kept getting missed: three of the four match lowerings tested only the bare
/// form, so `match n { 0 => { null }, _ => { [n] } }` answered null for every `n` while the
/// bare-arm spelling of the same function was right.
///
/// One predicate for all of them, because the previous arrangement was one copy each.
///
/// ⚠ Do NOT fold this together with `Parser::arm_is_null`, which looks similar and answers a
/// DIFFERENT question.  That one also counts `OpNullRefSentinel` — the shape a null arm has
/// AFTER this repair has run — because its callers (the return-delivery selectors
/// `tail_if_has_null_arm` and `tail_nonnull_arm_count`) run later in the pipeline and have to
/// recognise the repaired form.  This one runs BEFORE the repair
/// and must match only unrepaired nulls; teaching it the sentinel would make it re-repair its
/// own output.  Two predicates, two lifecycle stages, measured to disagree exactly once over
/// the 858-program corpus — and that one disagreement is the nested-block tail `arm_is_null`
/// recurses into and this deliberately does not.
///
/// It also does not peel the TOP, unlike `arm_is_null`.  Measured before leaving it that way:
/// 4323 spanned values arrive here over the corpus and peeling changes the answer **0** times,
/// because a spanned arm is never a null arm — the same structural fact that keeps
/// `Return`/`Break`/`Continue` unspanned in block-operator position.
///
/// loft#2339 — a block ARM that binds names first (`PN { name } => { …; null }`) arrives as the
/// `match_arm` block of its bindings whose last operator is the body BLOCK; the null is that
/// block's tail.  Not followed, the arm was left a value-less block beside value arms: the
/// interpreter answered null for every arm after it, the C backend refused it.
pub(super) fn arm_body_is_null(code: &Value) -> bool {
    match code {
        Value::Null => true,
        Value::Block(bl) if bl.name == FORWARD_CALL => false,
        Value::Block(bl) => bl.operators.last().is_some_and(|o| {
            matches!(o.unspan(), Value::Null)
                || (matches!(o, Value::Block(_)) && arm_body_is_null(o))
        }),
        _ => false,
    }
}

/// Does every path of `code` answer the bare `null` or leave — a `return`, `break`, `continue`
/// or halt — with at least one path answering the `null`, so the arm's own code carries no
/// value of the join's type?  A nested `match` (an `if` chain) whose arms are `null` or
/// `return` is one; an arm that only leaves is `never`, not a null arm.  Such an arm keeps its
/// code and takes the join's typed null BEHIND it: replacing it dropped its `return` (both
/// backends answered null), and leaving it untyped left the interpreter's chain reading a
/// slot the arm never wrote.  `@FR-N-Join`'s null arm, for an arm that is not the literal.
pub(super) fn yields_only_null(data: &crate::data::Data, code: &Value) -> bool {
    null_paths(data, code) == Some(true)
}

/// `Some(answers_null)` when every path of `code` answers the bare `null` or leaves — true when
/// at least one answers the `null` — and `None` when a path answers anything else.
fn null_paths(data: &crate::data::Data, code: &Value) -> Option<bool> {
    match code.unspan() {
        Value::Null => Some(true),
        Value::Return(_) | Value::Break(_) | Value::Continue(_) => Some(false),
        Value::Block(bl) if bl.name == FORWARD_CALL => None,
        Value::Block(bl) if is_block_divergent(&bl.operators) => Some(false),
        Value::Block(bl) => null_paths(data, bl.operators.last()?),
        Value::If(_, then_b, else_b) => Some(null_paths(data, then_b)? | null_paths(data, else_b)?),
        other => is_halt_call(data, other).then_some(false),
    }
}

/// The name of the block that spells a pass-1 PLACEHOLDER arm: a `match` arm calling a function
/// declared further down, which pass 1 cannot type and builds no IR for.  Left as the bare
/// `Value::Null` it was handed, it read as the `null` literal — to the arm joins (loft#2305) and to
/// the text-accumulator gate (`if_tail_yields_text`), which then answered differently on the two
/// passes and left a `text?` match to native's mixed-arm join.  Spelled apart, each
/// recogniser answers by the notion: no null arm, and an arm that yields a value, as the call
/// will on pass 2.  Pass-1 IR is never emitted, so nothing downstream sees it.
pub(super) const FORWARD_CALL: &str = "forward_call";

/// Spell a placeholder arm apart from the `null` literal (`FORWARD_CALL`), where
/// [`arm_body_is_null`] finds its bare `Value::Null`.
pub(super) fn mark_forward_call(code: &mut Value) {
    let stand_in = v_block(vec![Value::Null], Type::Unknown(0), FORWARD_CALL);
    match code {
        Value::Block(bl) if bl.name != FORWARD_CALL => {
            // The null [`arm_body_is_null`] finds: the block's last operator, or the tail of a
            // block that is its last operator.
            if let Some(last) = bl.operators.last_mut() {
                if matches!(last.unspan(), Value::Null) {
                    *last = stand_in;
                } else if matches!(last, Value::Block(_)) {
                    mark_forward_call(last);
                }
            }
        }
        Value::Null => *code = stand_in,
        _ => {}
    }
}

/// Returns true if the given AST value definitely returns on all code paths.
/// A block definitely-returns if its last statement is a `return`, or if it is
/// an `if` with an `else` where both branches definitely-return (recursive).
pub(crate) fn definitely_returns(val: &Value) -> bool {
    match val.tail() {
        Value::Return(_) => true,
        Value::If(_, t_branch, f_branch) => {
            // Both branches must definitely-return, and the else must not be null.
            !matches!(**f_branch, Value::Null)
                && definitely_returns(t_branch)
                && definitely_returns(f_branch)
        }
        _ => false,
    }
}

/// How the definition a method call reaches is chosen — see
/// [`Parser::parse_method_selecting`].
pub(crate) enum MethodSelect {
    /// The caller already knows the definition.
    Fixed(u32),
    /// `x.m(…)` on a concrete receiver: selected after the arguments, by name over the
    /// receiver's `dispatch` type; `fallback` is the attribute slot's routine.
    ByName {
        name: String,
        dispatch: Type,
        fallback: u32,
    },
}

/// `@FR-M-Match` — is `v` a PLACE, read the same each time it is read: a variable, or a field
/// or element of one at a constant or variable position?  A call, an expression that builds a
/// value, or anything else answers no, and the match binds it once.
pub(super) fn is_place(v: &Value, data: &crate::data::Data) -> bool {
    match v.unspan() {
        Value::Var(_) => true,
        Value::Call(d, args) if (*d as usize) < data.definitions.len() => {
            let name = data.def(*d).name();
            (name == "OpGetField" || name.starts_with("OpGetVector"))
                && args.first().is_some_and(|a| is_place(a, data))
                && args[1..]
                    .iter()
                    .all(|a| matches!(a.unspan(), Value::Int(_) | Value::Long(_) | Value::Var(_)))
        }
        _ => false,
    }
}

impl Parser {
    /// Consume the `=>` separator that follows a match-arm pattern.
    ///
    /// If the user wrote `->` instead (a common slip — `->` is the lambda
    /// return-arrow and an earlier tuple design draft used `->`
    /// for arms), emit a precise diagnostic and consume the wrong arrow
    /// so the arm-loop can continue and parse the body.  Without this
    /// recovery the surrounding loop spins on the unconsumed token,
    /// never reaching the body.
    pub(super) fn expect_match_arm_arrow(&mut self) {
        // @PLN46/@PLN25 — `expr_not_null` is a TRANSIENT marker ("the field access just
        // parsed is non-null"), consumed by the very next operator.  A PATTERN reads the
        // subject's fields to bind its captures, so the last capture parsed leaves the
        // marker set with nothing in the pattern to consume it — and the arm BODY then
        // inherits it.  The first `??` in the body reports that stale name: an arm body
        // `(p ?? 0) + (q ?? 0)` under `[(A { p } B { q } |A { p } C { r })]` warned
        // "'r' is 'not null'", naming a capture the body never mentions, and on the
        // `(p ?? 0) + (r ?? 0)` shape it told the author to delete the `r ?? 0` that is
        // doing the work (dropping it yields null).  The `=>` is the pattern→body
        // boundary every arm passes through, so reset here — the same reset the
        // statement boundary already does (parse_block, "leak into a LATER statement").
        self.expr_not_null = false;
        self.expr_not_null_name.clear();
        // The pattern ends here: seal the names it bound into this arm's frame, which the end of
        // the arm's body restores (`end_pattern_arm`).  A guard (`if n > 5`) is before the arrow
        // and reads them; the body reads them; nothing after the arm does.
        let frame = std::mem::take(&mut self.pattern_binds_pending);
        self.pattern_bind_frames.push(frame);
        self.pattern_names.clear();
        // Trace point: match arm-arrow consumption.  Captures whether
        // the parser is looking at `->` (wrong), `=>` (right), or
        // something else (recover via `recover_to`).  Recurring
        // vantage during match-pattern debugging (P206, plan-18).
        // Enable with `LOFT_TRACE=match`.
        crate::loft_trace!(
            match_arm,
            "expect arrow: peek_arrow={} peek_eq={} first_pass={}",
            self.lexer.peek_token("->"),
            self.lexer.peek_token("=>"),
            self.first_pass,
        );
        if self.lexer.peek_token("->") {
            if !self.first_pass {
                diagnostic!(
                    self.lexer,
                    Level::Error,
                    "match arm separator is `=>`, not `->`"
                );
            }
            self.lexer.has_token("->");
        } else if !self.lexer.has_token("=>") {
            // P206 + plan-18: emit the missing-arrow diagnostic, then
            // recover to the next arm boundary.  Without recovery, a
            // malformed pattern like `x @ 1 | x @ 2 => …` (where the
            // or-pattern loop's `parse_match_pattern` doesn't consume
            // `x @ N`) leaves the lexer parked on an unexpected token;
            // the surrounding scalar/tuple/enum match loop then
            // re-enters pattern parsing on the same unconsumed token
            // and spins.
            //
            // `token("=>")` already emitted "Expect token =>"; here we
            // skip ahead until a `,`, `}`, or `;` so the outer loop
            // can pick up the next arm or exit cleanly instead of
            // looping forever.
            if !self.first_pass {
                diagnostic!(self.lexer, Level::Error, "Expect token =>");
            }
            self.lexer.recover_to(&[",", "}", ";"]);
        }
    }

    // <block> ::= '}' | <expression> {';' <expression} '}'
    /// Does the definition being parsed take its return type FROM ITS BODY?
    ///
    /// True for a lambda, and only for a lambda. A lambda declares no return type, so its
    /// `returned()` reads `Void` while the body is parsed — the same value a function
    /// DECLARED with no return type has, and the opposite meaning: a placeholder waiting to
    /// be filled rather than a decision that nothing comes back.
    ///
    /// The name is the test the parser already uses for "is this a lambda" (`n___lambda_…`,
    /// minted by [`Parser::next_lambda_name`] in the same order on both passes).
    fn def_infers_its_return(&self) -> bool {
        self.context != u32::MAX
            && self
                .data
                .def(self.context)
                .label()
                .starts_with("n___lambda_")
    }

    /// Is the parser at `try {` — the one spelling of a `try` block (@C67)?
    fn at_try_block(&mut self) -> bool {
        if !matches!(self.lexer.peek().has, crate::lexer::LexItem::Identifier(ref t) if t == "try")
        {
            return false;
        }
        let link = self.lexer.link();
        self.lexer.cont();
        let brace = self.lexer.peek_token("{");
        self.lexer.revert(link);
        brace
    }

    /// `@FR-L-FnNested` — at a `fn name(…)` inside a body: it is read as `name = fn(…)`, and the
    /// lambda reads `name` inside its own body.  False, with nothing read, for any other
    /// `fn`.
    fn nested_fn_statement(&mut self) -> bool {
        let at = self.lexer.peek().clone();
        let Some((name, open)) = self.lexer.nested_fn_name() else {
            return false;
        };
        let key = super::vectors::nested_fn_key(&open);
        // Asked on pass 1, where the names above this one are the only ones bound.
        let taken = match self.nested_fns.get(&key) {
            Some((_, taken)) if !self.first_pass => *taken,
            _ => self.names_live_local(&name),
        };
        if self.first_pass && taken {
            self.lexer.specific(
                &at,
                Level::Error,
                &format!(
                    "'{name}' already names a variable here; give the function a name of its own"
                ),
            );
        }
        // A refused one binds nothing, so the variable it would have replaced is not reported too.
        self.lexer
            .nested_fn_as_bind(if taken { "_" } else { &name });
        self.nested_fns.insert(key, (name, taken));
        true
    }

    /// At a nested `fn` an earlier reading of these tokens made a bind of (`@FR-L-FnNested`): a
    /// calculated default is read where it stands and again in a function of its own.
    fn nested_fn_read_again(&mut self) -> bool {
        !self.nested_fns.is_empty()
            && self.lexer.fn_bind_open().is_some_and(|open| {
                self.nested_fns
                    .contains_key(&super::vectors::nested_fn_key(&open))
            })
    }

    /// Does `name` name a local or parameter whose binding has not ended (`@FR-B-Scope`)?
    fn names_live_local(&self, name: &str) -> bool {
        self.vars.name_exists(VarName::written(name)) && {
            let v = self.vars.var(VarName::written(name));
            !self.binding_ended(v)
        }
    }

    /// Skip one `{ … }` block, nested braces included, when the parser is at its `{`.
    pub(super) fn skip_braced_block(&mut self) {
        if !self.lexer.peek_token("{") {
            return;
        }
        let mut depth = 0;
        loop {
            if self.lexer.has_token("{") {
                depth += 1;
            } else if self.lexer.has_token("}") {
                depth -= 1;
                if depth == 0 {
                    break;
                }
            } else if self.lexer.peek().has == crate::lexer::LexItem::None {
                break;
            } else {
                self.lexer.cont();
            }
        }
    }

    pub(crate) fn parse_block(&mut self, context: &str, val: &mut Value, result: &Type) -> Type {
        // loft#1540 — an arm handed its SIBLING's function type converts with that type's
        // `const` parameters set aside: the join is the parameters BOTH arms declare `const`
        // (`parse_if`, `join_arm_into`), so an arm whose parameter is plain is not refused for
        // the order the arms were written in.  A declared destination still asks the direction
        // (`convert`) where the joined value meets it.
        let sibling_fn;
        let result = if matches!(context, "else" | "if" | "match_arm")
            && let Some(c) = result.function_consts()
            && c.bits() != 0
        {
            sibling_fn = result.with_function_consts(c.without_param_consts());
            &sibling_fn
        } else {
            result
        };
        // Cognitive complexity, charged here because `parse_block`'s `context` already names
        // the construct — one hook instead of one per parser entry point.  `match_arm` is
        // deliberately free: `parse_match` charges once for the whole construct, so a wide
        // flat dispatch stays cheap while nesting does not.
        let cc = match context {
            "if" | "for" | "while" => Some(1 + self.cc_nest),
            "else" => Some(1), // a plain `else` costs 1, with no nesting bonus
            "match_arm" => Some(0),
            _ => None,
        };
        if let Some(add) = cc {
            // Pass 2 only: the parser runs twice over every definition, so charging on both
            // doubles every score (`seq_ifs` read 16 for eight flat `if`s).  The nesting
            // depth still has to track on BOTH passes, or pass-1 bodies would be charged at
            // the wrong depth by a stale counter.
            if add > 0 && !self.first_pass {
                *self.complexity.entry(self.context).or_insert(0) += add;
            }
            self.cc_nest += 1;
            if !self.first_pass {
                let line = self.lexer.pos().line;
                let deepest = self.cc_deepest.entry(self.context).or_insert((0, 0));
                if self.cc_nest > deepest.0 {
                    *deepest = (self.cc_nest, line);
                }
            }
        }
        // @PLN152 step 5 — a nested block runs its own statement loop, which owns
        // `fit_armed`; without this the `if` BODY cleared the arming its own condition had
        // just used and the store was never split.  The fit belongs to the pair of
        // statements that produced it, so it is saved across every block this one contains
        // and restored for the loop that is still in the middle of that pair.
        let outer_fit = self.fit_armed.take();
        // `@FR-B-Scope` — this block is open while its statements parse.
        self.block_ord = self.block_ord.wrapping_add(1);
        self.block_path.push(self.block_ord);
        self.block_rebinds.push(Vec::new());
        // A loop's variable belongs to the loop's BODY (`@FR-B-Scope`, as in Rust): the `for`
        // header binds it, so this block is where it is bound.
        if matches!(context, "for" | "parallel for") {
            // Drained on BOTH passes, so a pass-1 binder never reaches a pass-2 body; recorded
            // on both too, under the pass's own key (loft#1700).
            let binders = std::mem::take(&mut self.pending_loop_binders);
            let lv = self.vars.current_loop_variable();
            for v in std::iter::once(lv).chain(binders) {
                if v != u16::MAX {
                    self.record_binding(v);
                }
            }
        }
        let links = self.link_binds.clone();
        let cc_ret = self.parse_block_inner(context, val, result);
        self.block_path.pop();
        if !self.first_pass {
            let left = std::mem::take(&mut self.link_binds);
            self.links_left = (!self.leaves_function(val)).then_some(left);
            self.join_link_binds(links, self.links_left.clone());
            self.report_link_writes(self.block_path.is_empty());
        }
        // A binding started after an earlier one ended (loft#1700) ends with this block: the
        // spelling names what it named before, so pass 2 opens every function on the same
        // variables pass 1 did.
        for (name, before) in self
            .block_rebinds
            .pop()
            .unwrap_or_default()
            .into_iter()
            .rev()
        {
            self.vars.set_name(VarName::written(&name), before);
        }
        self.fit_armed = outer_fit;
        if cc.is_some() {
            self.cc_nest -= 1;
        }
        cc_ret
    }

    /// `@FR-H-Drop` — a value no structure owns dies at the end of the statement that discarded
    /// it (loft#2861).  Left to the scope pass it lived to the end of the enclosing block (a
    /// lifted call, a literal's work ref), or nothing released it at all (a `vector` a call
    /// answered, an `if` choosing between two calls), so `w.pass_into(t, c);` kept its pass open
    /// for the rest of the function.  `n`, of type `t`, is bound to a hidden local in a block of
    /// its own — `{ _discard_N = value; }`, exactly the user's `{ q = value; }` — so the bind's
    /// own release runs at the statement's end on every shape.  It is marked as a name the user
    /// wrote, so it is `{ _q = value; }` to the passes after this one: a compiler temp is homed at
    /// the function's scope inside an `if` arm and its vector is never released there.  Only a
    /// type that owns a droppable: a store's free has no observable moment.  Answers whether it
    /// was bound.  `LOFT_NO_DISCARD_SCOPE=1` binds none.
    pub(super) fn held_discard(&mut self, n: &mut Value, t: &Type) -> bool {
        if !self.data.type_owns_droppable_anywhere(t)
            || !discards_a_fresh_value(n, &self.data)
            || crate::env_once!(std::env::var_os("LOFT_NO_DISCARD_SCOPE").is_some())
        {
            return false;
        }
        // A construction's deps name only its own work ref, which the bind takes over
        // (`construction_work_ref`): no store the hidden local views.
        let held_tp = if matches!(n.unspan(), Value::Block(bl) if bl.name == "Object") {
            t.without_deps()
        } else {
            t.clone()
        };
        let held = self.create_unique("discard", &held_tp);
        self.vars.mark_user_named(held);
        let value = std::mem::replace(n, Value::Null);
        *n = v_block(vec![v_set(held, value)], Type::Void, "discard");
        true
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one loop over the statements, each check reading the flags the statement before it set"
    )]
    fn parse_block_inner(&mut self, context: &str, val: &mut Value, result: &Type) -> Type {
        let mut last_fact = crate::data::AliasFact::Plain; // @PLN187
        if let Value::Var(v) = val
            && let Type::Reference(r, _) = self.vars.tp(*v).clone()
            && context == "block"
        {
            // We actually scan a record here instead of a block of statements
            // — the LHS is a pre-typed struct variable and `{ ... }` is its
            // body.  Disambiguate between struct-body `{ field: val, ... }`
            // and block-expression `{ expr }` (e.g. `{ S { a: 3 } }`) by peeking
            // at the first two tokens after `{`:
            //   - `ident :`  — struct body (canonical form).
            //   - `ident ,`  — likely struct-body typo (missing colons); keep
            //                  the struct-body path so parse_object's failure
            //                  produces the historical "Expect token ;"
            //                  diagnostic at the first bare identifier (test
            //                  INC#30 locks this wording).
            //   - anything else (e.g. `ident =`, `ident {`, `[`, a literal) —
            //                  block expression; fall through.
            let link = self.lexer.link();
            self.lexer.token("{");
            let looks_like_struct_body = self.lexer.has_identifier().is_some()
                && ((self.lexer.peek_token(":") && !self.lexer.peek_token(":="))
                    || self.lexer.peek_token(","));
            self.lexer.revert(link);
            if looks_like_struct_body {
                let prev_anon = std::mem::replace(&mut self.in_anonymous_object, true);
                self.parse_object(r, val);
                self.in_anonymous_object = prev_anon;
                return Type::Reference(r, Deps::none());
            }
        }
        // loft#1828 — the capture list reported just before this body stood where the body
        // belongs, so the author's body WAS that list: carry on as though the cure were
        // written (`is V { f } { … }`) with an arm of no value, which adopts its sibling's
        // type.  Demanding the `{` here reported the one mistake as four more `Expect token`
        // errors, at the `else` and beyond (the loft#989 discipline).  Only at exactly the
        // token after that list: any other body is the author's, and is read as one.
        if let Some(at) = self.capture_took_body.take()
            && at == self.lexer.peek().position
            && !self.lexer.peek_token("{")
        {
            // `never`, so the join adopts the sibling arm's type (`C-Never`) and the value's
            // consumers stay quiet: `void` here reported the one mistake again at every
            // use of the `if`'s value.
            *val = v_block(Vec::new(), Type::Never, "empty block");
            return Type::Never;
        }
        self.lexer.token("{");
        if self.lexer.has_token("}") {
            *val = v_block(Vec::new(), Type::Void, "empty block");
            return Type::Void;
        }
        let mut t = Type::Void;
        let mut l = Vec::new();
        let mut terminated: Option<&str> = None;
        // Whether a statement of THIS block left it unconditionally — `terminated` is cleared
        // once its warning is out, and this is the fact that outlives the warning.
        let mut diverged = false;
        // `(C-Never)` — a statement whose value never arrives (`x = if c { return 1 } else {
        // return 2 }`) ends the block's reachable part: the statements after it are parsed for
        // their diagnostics and kept out of the IR, which no run reaches (loft#2388).
        let mut unreachable_rest = false;
        // @PLN25/#585 guard-clause flow-narrowing: a `narrowed_non_null` push made INSIDE this
        // block (by a fall-through guard, below) holds only for the rest of THIS block, so record
        // the entry depth and restore it before returning. Without the restore the proof leaks to
        // sibling blocks / later functions (whose var slots collide), silently suppressing real
        // `(N-Store)` warnings.
        let nn_base = self.narrowed_non_null.len();
        // …and the same discipline for the INDEX in-bounds proofs a fall-through guard
        // establishes (`@FR-N-Domain`'s "guard" elision).  Same reason as above: a pair pushed
        // by a guard clause inside this block holds only for the rest of THIS block, and var
        // slots collide across functions, so leaking it would elide a `τ?` somewhere unrelated.
        let ib_base = self.index_bounded.len();
        // …and the DIVISOR proof, the third of `@FR-N-Domain`'s families, on the same discipline.
        let dz_base = self.divisor_nonzero.len();
        // …and the MATH family's sign proofs, on the same block discipline.
        let ms_base = self.math_sign_proven.len();
        let vp_base = self.variant_proven.len();
        let mut block_capture_aliases: Vec<(String, Option<u16>)> = Vec::new();
        // T1.7: track the start-position of the last expression for not-null diagnostics.
        let mut last_expr_peek = self.lexer.peek().clone();
        self.block_tail_null_literal = false;
        self.block_tail_empty_literal = false;
        // @PLN152 step 5 — the narrow store this block pushed LAST, and where it sits in `l`.
        // The fit-failure of a store lives across exactly one statement boundary: offered to
        // the statement that follows, and gone after it.  Held here rather than on the
        // parser because "the previous statement of THIS block" is a fact only this loop
        // has, and a nested block must not inherit it.
        let mut pending_fit: Option<crate::parser::fit::FitFusion> = None;
        let mut fit_store_at = 0usize;
        // `@FR-O-Borrow-Final` — where the block's last statement starts, and the count of
        // unsettled calls before it: the tail's value reads through one when the count moved.
        let mut tail_at = *self.lexer.pos();
        let mut tail_mark = self.unsettled_calls;
        loop {
            let line = self.lexer.pos().line;
            if line > self.line {
                if matches!(l.last(), Some(Value::Line(_))) {
                    l.pop();
                }
                l.push(Value::Line(line));
                self.line = line;
                // loft#665 piece 3 — where the parse is, so an internal panic points at the
                // user's line instead of a compiler source file (`parse_file`).
                self.compile_pos = Some(*self.lexer.pos());
            }
            if self.lexer.has_token(";") {
                continue;
            }
            // The statement before this one may hold a `loop-source-written` notice until
            // what follows it is known.
            self.settle_loop_write();
            if self.lexer.peek_token("}") {
                break;
            }
            // @PLN244 — a marker above the loop this statement is.
            if self.has_loop_mark() {
                continue;
            }
            self.state_trace("stmt");
            let stmt_at = *self.lexer.pos();
            // Where the statement's first token starts: `pos()` is the END of the token the
            // lexer holds, so a cure that inserts before the statement needs the peek.
            let stmt_start = *self.lexer.peek_pos();
            tail_at = stmt_at;
            tail_mark = self.unsettled_calls;
            // @C67 — loft has no `try { … } catch { … }`, and was refusing it as a bare
            // "Expect token ;" that named neither the decision nor the spelling to use.  Said
            // by name, then both blocks are skipped so nothing cascades.  Only `try` directly
            // followed by `{`: a variable called `try` stays an ordinary name.
            if self.at_try_block() {
                if !self.first_pass {
                    // At the `try` the parser is holding, not the token before it.
                    let at = self.lexer.peek().clone();
                    self.lexer.specific(
                        &at,
                        Level::Error,
                        "loft has no `try`/`catch` — an operation that can fail answers a value \
                         you test: `r = f(); if r == null { … }`, or `f() ?? <default>`.  An \
                         internal fault is not caught; it stops the program so its supervisor \
                         sees it",
                    );
                }
                self.lexer.cont();
                self.skip_braced_block();
                if matches!(self.lexer.peek().has, crate::lexer::LexItem::Identifier(ref t) if t == "catch")
                {
                    self.lexer.cont();
                    if matches!(self.lexer.peek().has, crate::lexer::LexItem::Identifier(_)) {
                        self.lexer.cont();
                    }
                    self.skip_braced_block();
                }
                continue;
            }
            // detect file-scope-only declarations inside a block and
            // emit a single clean diagnostic instead of cascading parse
            // errors like "Expect token =" + "Expect constants to be in
            // upper case".  `fn` is special-cased because `fn(args) {...}`
            // is also a lambda expression — only reject `fn <name>(...)`.
            let nested_fn = if self.lexer.peek_token("fn") {
                self.nested_fn_statement()
            } else {
                self.nested_fn_read_again()
            };
            let bad_kw: Option<&'static str> = if self.lexer.peek_token("struct") {
                Some("struct")
            } else if self.lexer.peek_token("enum") {
                Some("enum")
            } else if self.lexer.peek_token("type") {
                Some("type")
            } else if self.lexer.peek_token("interface") {
                Some("interface")
            // @F47 — library imports / module system (use forms, pub)
            } else if self.lexer.peek_token("use") {
                Some("use")
            } else if self.lexer.peek_token("pub") {
                Some("pub")
            } else if self.lexer.peek_token("operator") {
                // @C63 — an operator is a method of its type, defined at file scope as a `fn` is.
                Some("operator")
            } else if self.lexer.peek_token("fn") {
                // distinguish `fn(args)` (lambda) from `fn name(args)`.
                let lexer_link = self.lexer.link();
                self.lexer.token("fn");
                let is_named_fn =
                    !matches!(self.lexer.peek().has, crate::lexer::LexItem::Token(t) if t == "(");
                self.lexer.revert(lexer_link);
                if is_named_fn { Some("fn") } else { None }
            } else {
                None
            };
            if let Some(kw) = bad_kw {
                if !self.first_pass {
                    // About the token the parser is HOLDING, not about anything it has
                    // consumed: the offending keyword is still the current token here
                    // (`token(kw)` below is what consumes it).  So this site names its
                    // position rather than taking `report_pos`'s consumed-source default,
                    // which would put the caret on the line above.
                    let at = self.lexer.peek().clone();
                    // @C63 — a plain nested `fn` was read as a local (`nested_fn_statement`); a
                    // generic one, or one marked `pub`, is refused.
                    self.lexer.specific(
                        &at,
                        Level::Error,
                        &format!(
                            "'{kw}' definitions must be at file scope, not inside a function or block"
                        ),
                    );
                }
                // Consume the offending declaration: skip until the matching
                // top-level `}` or the outer block's `}`/`;`.
                self.lexer.token(kw);
                let mut depth: i32 = 0;
                while depth >= 0 {
                    if self.lexer.has_token("{") {
                        depth += 1;
                    } else if self.lexer.peek_token("}") {
                        if depth == 0 {
                            break;
                        }
                        self.lexer.token("}");
                        depth -= 1;
                    } else if self.lexer.peek().has == crate::lexer::LexItem::None {
                        break;
                    } else {
                        self.lexer.cont();
                    }
                }
                self.lexer.has_token(";");
                continue;
            }
            // Warn about unreachable code after an unconditional terminator.
            if let Some(kind) = terminated {
                if !self.first_pass {
                    // About the token the parser is HOLDING — the first token of the
                    // unreachable statement, which is what the caret should sit on.  So
                    // this site names its position rather than taking `report_pos`'s
                    // consumed-source default, which would point at the terminator above.
                    let at = self.lexer.peek().position;
                    self.lexer.pos_diagnostic_coded(
                        Level::Warning,
                        &at,
                        "unreachable-code",
                        &format!("Unreachable code after {kind}"),
                    );
                    self.lexer.fix_last(crate::diagnostics::Fix {
                        kind: crate::diagnostics::FixKind::Mechanical,
                        title: "delete the unreachable statements".to_string(),
                        condition: None,
                        edit: None,
                        concept: "functions",
                        concept_ref: "@F16",
                    });
                }
                // Only warn once per terminator
                terminated = None;
            }
            let mut n = Value::Null;
            last_expr_peek = self.lexer.peek().clone();
            // Hint the block's expected enum so a bare
            // value-position variant tail (`fn f() -> Light { Red }`, or an
            // `if c { Red } else { Green }` block) resolves against it.  SAVE and
            // RESTORE the prior hint rather than clearing to Unknown, so sibling
            // statements / if-branches under the same expected type each still see
            // it (clearing made only the FIRST branch of an `if`-return resolve).
            let saved_expected = self.expected.clone();
            // @PLN90 W8 — thread a VECTOR result type into the block's statements too (not just
            // enum tails), so an empty `[]` value-tail (`match e { _ => { [] } }`) is TYPED and
            // materialises a REAL empty vector instead of folding to `Void`. Without it the empty
            // arm collapses, desyncing single-line (a `Null` else) vs multi-line (a `return null`
            // fallthrough) delivery — a layout-sensitive fragility. Mirrors the enum-tail hint and
            // the explicit-`return []` type-threading (@P365). The fresh-vector-in-arm double
            // `OpFreeRef` this exposes is PRE-EXISTING (a non-empty `{ [7,8,9] }` arm has it too)
            // and POISON-idempotent — not introduced here.
            // `@FR-T-Chk` — the declared result is the expected type of the block's tail, as a
            // parameter's is of an argument, so more than the enum and the vector ride it.  A
            // KEYED result: `[K { … }]` infers `vector<K>` wherever it stands, so a keyed tail
            // has no other way to say which container to build.  An INTERPOLATION TARGET
            // (@PLN124): `fn q(name: text) -> Query { "hi {name}" }` has no other way to say
            // which type the string builds, and LOFT_LITERALS.md § "Building a value instead of
            // text" lists the return type beside the assignment and the parameter;
            // `interpolation_target` is a pure lookup (Reference → struct → defines `lit`), so
            // the gate costs a def-table probe on block tails whose result is a struct.  A
            // `fn(…)` result: `fn make() -> fn(integer) -> integer { |x| { x * 2 } }` has no
            // other way to say what `x` is.  A TUPLE result: a member whose parse needs the
            // expected type (a bare variant, an empty collection literal) resolves against it
            // here as a DECLARED LOCAL of the same type does from `var_tp`; `seeds_tuple_hint`
            // is the one home for the tuple question, asked at the argument sites too.  And
            // `yield` is the SAME question about the same declared type, so the list is one
            // home both spellings read (`seed_leaving_value_hint`).
            self.seed_leaving_value_hint(result);
            // @PLN46/@PLN25: `expr_not_null` is a TRANSIENT marker — "the field access just
            // parsed is non-null" — used by the very next operator (`p.field ?? d`'s defended
            // read, the redundant-null-check on `p.field == null`). A field access that ENDS a
            // statement (`m.value = 20;`) leaves it set with nothing to consume it, so it would
            // leak into a LATER statement's null-check and mis-fire "redundant null check" on an
            // unrelated operand (surfaced by F2: `m.value`/`cur.value` became non-null, so
            // `while cur != null` wrongly warned "always true" naming the stale 'value'). Reset
            // it at each statement boundary; the within-statement `?? d` / `== null` tracking is
            // untouched (both operand and consumer parse inside this one `self.expression`).
            self.expr_not_null = false;
            // `@FR-E-Uncomp-Seen` — arm the preceding store's fit status for THIS statement, and
            // only when it opens with `if`: that is the whole of the adjacency rule, and the
            // `take` is what makes it one statement wide rather than "until someone asks".
            let (armed, unfused) = match pending_fit.take() {
                Some(c) if self.lexer.peek_token("if") => (Some(c), None),
                other => (None, other),
            };
            // C127 — death one: the next statement does not open with `if`, so no `!place`
            // can reach this store's fit status.  `retire_fit_candidate` is the one home for
            // all three deaths.
            self.retire_fit_candidate(unfused);
            self.fit_armed = armed;
            self.fit_candidate = None;
            // Statement position, decided by the ONE reader that knows it.  A
            // statement beginning with `if` or `match` has its value discarded
            // (`@FR-F-Block`), so its arms need not agree with each other; a value-position
            // one never starts its statement (`v = if …` starts with `v`), which is what
            // makes a single peek sufficient.  `parse_if` consumes the flag, so a nested
            // value-`if` inside a statement one does not inherit it.
            let saved_stmt_if = self.stmt_if_pending;
            self.stmt_if_pending = self.lexer.peek_token("if") || self.lexer.peek_token("match");
            let pending_before = self.pending_arm_mismatch.take();
            let outer_walk_mark = std::mem::replace(&mut self.walk_write_mark, false);
            t = self.expression(&mut n);
            let walk_marked = std::mem::replace(&mut self.walk_write_mark, outer_walk_mark);
            if self.lexer.has_token("..") {
                self.lexer.has_token("=");
                // `@FR-I-Cursor` — `r = a..b as iterator<T>` meant the parenthesised cast.
                let end_cast = self.range_end_casts_to_cursor();
                if end_cast {
                    self.refuse_range_end_cast();
                }
                if !self.lexer.peek_token(";") && !self.lexer.peek_token("}") {
                    let mut discard_till = Value::Null;
                    self.expression(&mut discard_till);
                }
                if !self.first_pass && !end_cast {
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "a range is not a value — iterate it in a `for` loop or cast it to a \
                         cursor with `(a..b) as iterator<integer>`"
                    );
                }
            }
            last_fact = std::mem::take(&mut self.operand_fact); // @PLN187
            self.state_trace_value(&stmt_at, &t);
            self.state_trace_vars(&stmt_at);
            // `@FR-H-Write-Else` — an `else` left over after a whole statement can only be a
            // store's failure arm: an `if` or a value-`if` has already consumed its own.
            if self.lexer.peek_token("else") {
                self.parse_store_else(&mut n);
                t = Type::Void;
            }
            if unreachable_rest {
                // Behind a value that never arrives: parsed, not kept.
                self.lexer.has_token(";");
                if self.lexer.peek_token("}") {
                    break;
                }
                continue;
            }
            // `(C-Never)` — a local bound to a value that never arrives has no value to hold:
            // the statement is the diverging value itself.  Its local is typed `Never`, which
            // the slot allocator gives no slot, so the store into it was dropped with its
            // `return`s (a text local: the function answered the code after it) or its read
            // was an internal error (an integer).  An error's poison is a `Never` local too —
            // reported already, in a program that will not run — so a parse with an error
            // leaves the statement as it was: rewritten there, the parse lost its footing and
            // added an "Expect token ;" to a program's own two errors.
            if !self.first_pass
                && self.lexer.diagnostics().error_count() == 0
                && let Value::Set(v, rhs) = n.unspan()
                && matches!(self.vars.tp(*v).base(), Type::Never)
                && !matches!(rhs.unspan(), Value::Null)
            {
                n = (**rhs).clone();
                t = Type::Never;
                unreachable_rest = true;
                terminated = Some("a value that never arrives");
                self.lexer.has_token(";");
            }
            self.block_tail_null_literal = matches!(&last_expr_peek.has, LexItem::Token(tok) if *tok == "null")
                && matches!(n.unspan(), Value::Null);
            // loft#2407 — a tail `[]` read with no element type (`parse_vector`'s `Insert([Null])`).
            self.block_tail_empty_literal = matches!(&last_expr_peek.has, LexItem::Token(tok) if *tok == "[")
                && match n.unspan() {
                    Value::Null => true,
                    Value::Insert(items) => matches!(items.as_slice(), [Value::Null]),
                    _ => false,
                };
            self.stmt_if_pending = saved_stmt_if;
            // @PLN152 step 5 — a `!place` in that `if`'s condition took the fit temp, so
            // split the store that is already in `l`: the checked cast binds the temp, and
            // the store's own range guard now reads it.  Values are unchanged by
            // construction — an out-of-range subject casts to null and `OpRangeDefault`
            // answers the same default it answered for the raw value, and an in-range one
            // passes straight through.
            // C127 — death two: the `if` ran but its condition named no `!place` of this
            // store, so the candidate comes back with no temp.
            let retired = self.fit_armed.take();
            if retired.as_ref().is_some_and(|f| f.fit_var.is_none()) {
                self.retire_fit_candidate(retired.clone());
            }
            if let Some(fit) = retired.and_then(|f| f.fit_var.map(|v| (f, v))) {
                let (cand, fit_var) = fit;
                let mut composed = Value::Null;
                if let Some(slot) = crate::parser::fit::guard_slot(&self.data, &mut l[fit_store_at])
                    && let Value::Call(_, guard_args) = slot.unspan_mut()
                {
                    composed = std::mem::replace(&mut guard_args[0], Value::Var(fit_var));
                }
                debug_assert!(
                    !matches!(composed, Value::Null),
                    "@PLN152 armed a store whose range guard could not be found"
                );
                self.dn4_checked_cast(&mut composed, &Type::Integer(cand.spec), &crate::data::I64);
                l.insert(fit_store_at, v_set(fit_var, composed));
            }
            // …and CONFIRM it here, where the `;` is finally visible.  `@FR-F-Block` discards
            // a block's value *"only where the BLOCK itself is a statement — a `;`-terminated
            // one"*, and a leading `if` does not prove that: a function TAIL also begins its
            // statement, and there the value is the function's, so its arms must still agree
            // (`fn t() { if c { 2 } else { "a" } }` is a real error, `parse_errors::wrong_if`).
            // The gate below therefore RECORDS the mismatch instead of reporting it, and this
            // is where it is either dropped — the construct was a statement — or reported.
            // Deciding here rather than by looking ahead is what keeps the lexer untouched:
            // a scan to the end of the construct has to re-lex it, and reverting that left
            // the parser mis-positioned on 250 tests.
            if let Some(m) = self.pending_arm_mismatch.take()
                && !self.lexer.peek_token(";")
            {
                self.arm_mismatch_report(&m);
            }
            self.pending_arm_mismatch = pending_before;
            self.expected = saved_expected;
            // Track unconditional terminators at block scope.
            // if/else/loop/match contain terminators inside branches — not unconditional.
            match &n {
                Value::Return(_) => terminated = Some("return"),
                Value::Break(_) => terminated = Some("break"),
                Value::Continue(_) => terminated = Some("continue"),
                _ => {}
            }
            diverged |= terminated.is_some();
            // A PROJECTION proof holds for the first statement of the block and no further.
            // Unlike a name's, its lifetime cannot be tracked — anything reaching any part of
            // the path invalidates it, including a call the parser cannot see through — so it
            // is dropped after one statement rather than reasoned about.  That is exactly what
            // keeps `if !db.map[k] { … } else { db.map[k].val }` narrowed while
            // `else { f(); db.map[k].val }` is not, and it errs toward WARNING, which is the
            // safe direction: a missed narrowing costs a diagnostic on correct code, a wrong
            // one costs silence on a null read.
            self.narrowed_non_null_exprs.clear();
            // @PLN25/#585 guard-clause flow-narrowing: after `if <null-test> { <unconditional
            // exit> }` WITHOUT an else, the null case has already left the block, so the
            // fall-through proves the tested var non-null for the rest of THIS block — the same
            // fact `if v { … }` establishes for its THEN branch, applied to the fall-through.
            // Conservative: only a SIMPLE negated-nullness test of one name (`!v` / `v == null`,
            // i.e. `narrowing_from_condition` proving `v` non-null on the ELSE side) and only an
            // UNCONDITIONALLY divergent body with no else. A body that can fall through, a
            // `v != null` / truthy `v` guard (fall-through is the NULL case), or a compound
            // condition all correctly decline to narrow (they still warn).
            // `@FR-N-Guard` — a guard whose test is an `||` of tests (`if a || p == null {
            // return … }`) fails every one of them on the fall-through, so each disjunct proves
            // its else side there: one test is the one-disjunct case.
            if let Value::If(test, true_code, false_code) = n.unspan()
                && matches!(false_code.unspan(), Value::Null)
                && let Value::Block(bl) = true_code.unspan()
                && guard_cannot_fall_through(&self.data, &bl.operators)
            {
                for d in disjuncts(test) {
                    match self.narrowing_from_condition(d) {
                        Some((v, false)) if !self.narrowed_non_null.contains(&v) => {
                            self.narrowed_non_null.push(v);
                        }
                        // `if v != null { return … }`: the fall-through is where `v` is null.
                        Some((v, true)) if !self.narrowed_null.contains(&v) => {
                            self.narrowed_null.push(v);
                        }
                        _ => {}
                    }
                }
            }
            // The INDEX twin of the guard clause above, on the same three conditions — no else,
            // an unconditionally divergent body, and a condition that proves the fact on the
            // FALL-THROUGH.  `if idx < 0 or idx >= len(v) { return … }` states the bad case and
            // leaves, so the rest of this block has `v[idx]` in-bounds; `@FR-N-Domain` names a
            // GUARD among its elisions and this is one, but only the `if idx < len(v) { … }`
            // spelling was ever read, so the promise depended on which way the test was written
            // (published `stage` 0.18.1 `frame_of` writes the second).
            if let Value::If(test, true_code, false_code) = n.unspan()
                && matches!(false_code.unspan(), Value::Null)
                && let Value::Block(bl) = true_code.unspan()
                && guard_cannot_fall_through(&self.data, &bl.operators)
            {
                let caps = std::collections::HashMap::new();
                for d in disjuncts(test) {
                    for pair in
                        crate::parser::operators::collect_guard_pairs_negated(d, &self.data, &caps)
                    {
                        if !self.index_bounded.contains(&pair) {
                            self.index_bounded.push(pair);
                        }
                    }
                }
                // The DIVISOR twin, and the reason all three of these sit together: `if d == 0 {
                // return … } … a / d` is the index gap one family over, and the fact was already
                // being computed — `divisor_proof_from_condition` answers "proven on the ELSE
                // side" for `d == 0` — with nothing consuming it on the fall-through.  Walking
                // `@FR-N-Domain` as a RULE rather than as a site is what turned that up: one
                // promise, three families, three sets of admissible spellings.
                for d in disjuncts(test) {
                    if let Some((v, false)) = self.divisor_proof_from_condition(d)
                        && !self.divisor_nonzero.contains(&v)
                    {
                        self.divisor_nonzero.push(v);
                    }
                    // …and the MATH twin: `if x < 0.0 { return … } … sqrt(x)` is the same
                    // guard clause one family over.
                    if let Some((v, sg, false)) = self.math_sign_proof_from_condition(d)
                        && !self.math_sign_proven.iter().any(|(slot, _)| *slot == v)
                    {
                        self.math_sign_proven.push((v, sg));
                    }
                    // …and the VARIANT twin (`@FR-N-Guard` × `@FR-E-Is`): `if s is not Circle {
                    // return … }` (or `if !(s is Circle) { return … }`) proves `s` is `Circle`
                    // (or in `V₁ | … | Vₖ`) for the rest of this block.
                    if let Some((subj, discs, false)) = self.variant_proof_from_condition(d) {
                        self.prove_variant(subj, discs);
                    }
                }
                let test = test.clone();
                self.end_proofs_written_in(&test);
            }
            let guard_capture_binds =
                if let Some((caps, binds)) = self.pending_guard_captures.take() {
                    for (name, v_nr) in caps {
                        let old = self.name_capture(&name, v_nr);
                        block_capture_aliases.push((name, old));
                    }
                    binds
                } else {
                    Vec::new()
                };
            // `@FR-N-Guard` — an `assert` proves its condition on the fall-through: a failed
            // assert halts, and it is checked in every build.  So it feeds the same four
            // families as the guard clause above, from the condition's THEN side.
            if let Some(test) = self.assert_condition(&n) {
                let test = test.clone();
                // Every fact the condition proves where it holds — `assert(a != null && b !=
                // null)` proves BOTH (`t₁ && t₂` proves what each tᵢ proves).  The single-fact
                // `narrowing_from_condition` answers a compound with its FIRST fact only, which
                // narrowed `a` and left `b` nullable: two reads of one shape answered apart.
                for (v, p) in self.narrowings_from_condition(&test) {
                    if p && !self.narrowed_non_null.contains(&v) {
                        self.narrowed_non_null.push(v);
                    }
                }
                let caps = std::collections::HashMap::new();
                for pair in crate::parser::operators::collect_guard_pairs(&test, &self.data, &caps)
                {
                    if !self.index_bounded.contains(&pair) {
                        self.index_bounded.push(pair);
                    }
                }
                if let Some((v, true)) = self.divisor_proof_from_condition(&test)
                    && !self.divisor_nonzero.contains(&v)
                {
                    self.divisor_nonzero.push(v);
                }
                if let Some((v, sg, true)) = self.math_sign_proof_from_condition(&test)
                    && !self.math_sign_proven.iter().any(|(slot, _)| *slot == v)
                {
                    self.math_sign_proven.push((v, sg));
                }
                if let Some((subj, discs, true)) = self.variant_proof_from_condition(&test) {
                    self.prove_variant(subj, discs);
                }
                self.end_proofs_written_in(&test);
            }
            // `@FR-I-Replace` — a statement that may replace an enclosing walk's source is
            // bracketed by two empty `walk replace` blocks, where the isolation puts the walk's
            // copy; its own statements stay where they are, in this block's scope.
            let bracket_walk_write = walk_marked
                && !matches!(n.unspan(), Value::Null)
                && !matches!(n.unspan(), Value::Insert(ls) if ls.is_empty());
            if bracket_walk_write {
                l.push(v_block(Vec::new(), Type::Void, "walk replace"));
            }
            if let Value::Insert(ls) = n {
                let spliced = !ls.is_empty();
                Self::move_insert_elements(&mut l, ls);
                // The statement's own parts are spliced flat, so mark where it ENDS: a
                // `Line` marker is the statement boundary the scope pass reads, and without it
                // `v = [mk(2)]` and `v = []; v += [mk(2)]` on one line lower to the same
                // statements (`(H-Drop)`'s reassignment clause releases between them).  The
                // next statement's own marker replaces it when the line advances, and the
                // block's end drops a trailing one.
                if spliced && !matches!(l.last(), Some(Value::Line(_))) {
                    l.push(Value::Line(self.line));
                }
                // preserve `Type::Rewritten(_)` when flattening an
                // Insert.  A first-pass `parse_object` struct literal
                // returns `Type::Rewritten(Type::Reference(_))` together
                // with a Value::Insert body that has no terminating
                // Var — the Rewritten tag is the only signal that a
                // value of that type is produced.  Blindly resetting
                // `t = Void` here caused `x = { S { a: 3 } }` to infer
                // `x: void` in first_pass, which then tripped the
                // "cannot change type from void to S" diagnostic in
                // second_pass when the real Reference(S) type arrived.
                //
                // …and preserve `Type::Never` for the same reason: a `return` whose value is
                // COPIED into the caller's buffer (`return b.items`, a projection of a local)
                // is lowered as an Insert of copy, frees and the `return` itself, and the
                // statement still diverges.  Reset to Void, the arm read as a statement and
                // the `if` around it as one too, so a sibling `else { head(n) }` had its
                // value dropped and the function answered an empty vector — silently, on
                // both backends, while the diverging arm's own path was right.
                if !matches!(t, Type::Rewritten(_) | Type::Never) {
                    t = Type::Void;
                }
            } else if match t {
                Type::Void | Type::Never => false,
                // On the first pass a call to a function declared further down is typed
                // `Unknown`: whether the statement yields a value is not known yet, and taking
                // it for one wrapped a `match` whose arms return nothing in a `Drop` and
                // demanded the `;` `@FR-F-Block` asks only of a value (loft#2312).  The second
                // pass knows the type and decides.
                Type::Unknown(_) => !self.first_pass,
                _ => true,
            } && (self.lexer.peek_token(";") || *result == Type::Void)
            {
                // `@FR-F-Unread` (@C201) — a dropped call result is warned (`dropped-result`) and counted
                // by the coding standard's census.  `_ = f()` drops one on purpose: that
                // statement is a bind, not a value statement, so it never reaches here.
                if !self.first_pass && !self.default {
                    let callee = match n.unspan() {
                        // A routine declared with no result answers nothing to read, whatever
                        // type the statement carries (a call through a nullable receiver is
                        // typed by its null branch).
                        Value::Call(c, _)
                            if matches!(self.data.def_type(*c), DefType::Function)
                                && !self.data.def(*c).name().starts_with("Op")
                                && !matches!(self.data.def(*c).returned.base(), Type::Void) =>
                        {
                            Some(self.data.def(*c).original_name().clone())
                        }
                        Value::CallRef(..) => Some("a function value".to_string()),
                        _ => None,
                    };
                    if let Some(callee) = callee {
                        if crate::cs_census::on() {
                            let detail = format!("{callee} -> {}", self.data.type_name_str(&t));
                            crate::cs_census::note(
                                &mut self.data,
                                "dropped",
                                self.context,
                                stmt_at.line,
                                detail,
                            );
                        }
                        self.warn_dropped_result(&callee, &stmt_start);
                    }
                }
                if self.held_discard(&mut n, &t) {
                    l.push(n);
                } else {
                    l.push(Value::Drop(Box::new(n)));
                }
                // A DROPPED value is not the block's value.  Every statement but the LAST
                // reaches the `t = Type::Void` at the foot of this loop, so only a tail
                // could keep a type here — and a tail is dropped exactly when the enclosing
                // definition returns nothing, which is the one case where the block's type
                // and the signature must agree and did not.  `--interpret` ignored the
                // mismatch and ran; `--native` takes the signature from the DECLARED return
                // (void, right) and the body's trailing value from the block's INFERRED type,
                // so it emitted `0 as u8` inside a `()` function and rustc refused the
                // generated file.  On the interpreter the
                // same block type kept a dropped struct-literal tail alive to program exit
                // ("1 stores not freed").  `fn main() { f(); }` — the same IR down to the
                // `drop` — always worked on both, because the `;` sent the statement round
                // the loop to that reset.
                //
                // Narrow, because `result == Void` reaches here meaning two different
                // things and only one of them is a decision:
                //
                //   * a FUNCTION BODY (`context == "return from block"`) of a definition
                //     declared with no return type — the decision, and the case above;
                //   * a placeholder that something else will fill in.  A LAMBDA declares no
                //     return type either, so its body carries the same Void while its
                //     return type is INFERRED from this very `t`; and a `{ … }` in
                //     statement position is parsed against Void even when it is the TAIL of
                //     an enclosing block, which is the value that block yields.
                //
                // Both placeholders were measured, not reasoned about: zeroing `t` for a
                // lambda gave every stored short `|x| { … }` a void return (`parse_map`
                // then refuses it with D-clo-2's "cannot infer the type of the function
                // passed to `map`"), and zeroing it for a nested block made
                // `x = {{ …; count }}` infer void.
                if context == "return from block" && !self.def_infers_its_return() {
                    t = Type::Void;
                }
            } else {
                l.push(n);
            }
            if bracket_walk_write {
                l.push(v_block(Vec::new(), Type::Void, "walk replace end"));
            }
            // @PLN152 step 5 — offer this statement's narrow store to the next one, but only
            // once the pushed node really carries the `OpRangeDefault` guard the fused form
            // rewrites.  Asked of the node rather than assumed from the seam, so a shape this
            // cannot split can never reach the point where a `!` has already been redirected
            // to a temp nothing binds.  A candidate raised inside a nested block fails the
            // same test, because the node pushed here is the enclosing construct.
            // C127 — death three: the pushed node carries no `OpRangeDefault` slot to
            // rewrite, so the pair could never have fused whatever the next statement says.
            let raised = self.fit_candidate.take();
            let has_slot = l
                .last()
                .is_some_and(|last| crate::parser::fit::has_guard_slot(&self.data, last));
            if !has_slot {
                self.retire_fit_candidate(raised.clone());
            }
            pending_fit = raised.filter(|_| has_slot);
            fit_store_at = l.len().saturating_sub(1);
            if self.lexer.peek_token("}") {
                break;
            }
            // loft#1496 — past that `break`, the statement just pushed is NOT this block's
            // value: another statement follows it.  So a BRANCH here is a statement, nothing
            // reads what its arms yield, and an arm that dropped its tail must stop claiming
            // the dropped value's type.  Left claiming it, the interpreter's eval stack was
            // one short of what the arm promised and every read after the branch was
            // misaligned: `t = 0; if n > 0 { t += 1; } else { 5 }; return t` answered null
            // for `n == 0`, and with two locals live across the branch, both of them.
            //
            // Decided HERE and not inside the arm, because the arm cannot tell.  Measured: the
            // same `result == Void` and the same `Drop` reach the else arm of
            // `if n > 0 { …; return b.items; } else { head(n) }`, whose value IS the
            // function's, so voiding on either of those facts made that function return
            // nothing at all.  What separates the two cases is only whether anything follows
            // the branch, which is what this point in the loop knows and the arm does not.
            if let Some(last) = l.last_mut() {
                Self::void_dropped_statement_arms(last);
            }
            // Preserve Never for blocks that end with return/break/continue.
            if !matches!(t, Type::Never) {
                t = Type::Void;
            }
            last_fact = crate::data::AliasFact::Plain;
            match l.last() {
                Some(
                    Value::If(_, _, _) | Value::Loop(_) | Value::Block(_) | Value::Parallel(_),
                ) => (),
                // `@FR-L-FnNested` — a definition ends at its body, as one at file scope does.
                _ if nested_fn => (),
                _ => {
                    if !self.lexer.token(";") {
                        // L1: recover to the next statement boundary or the
                        // block end so a missing `;` doesn't cascade into
                        // "Expect token }", "Expect constants to be in upper
                        // case style", etc. on the following lines.
                        if self.lexer.recover_to(&[";", "}"]) {
                            self.lexer.has_token(";");
                            continue;
                        }
                        break;
                    }
                }
            }
            if !guard_capture_binds.is_empty() {
                l.extend(guard_capture_binds);
            }
        }
        // C127 — death four: the store was this block's last statement, so no `if` follows it.
        self.retire_fit_candidate(pending_fit.take());
        self.lexer.token("}");
        if matches!(l.last(), Some(Value::Line(_))) {
            l.pop();
        }
        if unreachable_rest {
            t = Type::Never;
        }
        // A function body that RETURNED before its last statement cannot fall off its end:
        // the statements after the `return` are the `unreachable-code` warning's, and the
        // body's value is the returned one.  Typed by its last statement instead, `fn f() ->
        // integer { return 3; println("after"); }` drew a second, false error — *"expected
        // integer, got void on return from block"* — about a fall-off no path reaches.  The
        // unreachable statements are dropped with it, so the body is exactly the one that
        // ends at its `return`: kept, `--native` emitted the last of them as the function's
        // `return` value and rustc refused the file.  Only the function body: a loop body or
        // a branch arm is typed for its enclosing construct, and `Never` there changes which
        // arm decides a join.
        if diverged
            && context == "return from block"
            && matches!(t.base(), Type::Void)
            && let Some(at) = l
                .iter()
                .position(|s| matches!(s, Value::Return(_) | Value::Break(_) | Value::Continue(_)))
        {
            l.truncate(at + 1);
            t = Type::Never;
        }
        // A block that YIELDS a value must not have dropped its own tail.
        //
        // Every `{ … }` reaching `expression` is parsed against `Type::Void` — it is a
        // STATEMENT block as far as that site can tell — so its tail is wrapped in a `Drop`.
        // That is right for a statement, and wrong for a block whose value someone reads:
        // `fn f() -> integer { { 5 } }` answered `null` on `--interpret` and `0` on
        // `--native`, silently, and `fn g() -> integer { n = 5; { n } }` answered `5` on one
        // backend and `0` on the other. The TYPE flowed out correctly the whole time — `t`
        // is the tail's type, which is how the function type-checked — and only the value
        // was thrown away.
        //
        // Undone here rather than prevented at the parse, because this is the first point
        // that knows which statement turned out to be the LAST one, and because the expected
        // type the parse site would need is not threaded for a plain scalar. The rule is
        // local and total: a block typed as a value
        // ends in that value; whether anyone WANTS it is the enclosing level's question, and
        // the enclosing level wraps this whole block in a `Drop` of its own when the answer
        // is no.
        //
        // `t` is `Void` for a tail that was legitimately dropped — the `;` form, whose reset
        // runs at the foot of the loop, and the body of a function declared with no return
        // type (`@FR-F-Drop`) — so both are untouched.
        //
        // Restricted to a bare `{ … }`, which is the only context that reaches here with a
        // `Void` it did not mean.  A `for` / `while` / `parallel for` / `fields` body is
        // handed `Void` because it IS a statement — its tail cannot be anyone's value — and
        // undoing the drop there leaks whatever the tail returned: measured, `for i in 0..8
        // { dcr_make(i) }` leaked one store per round, the leak `@FR-H-Drop` rules out.
        if context == "block"
            && !matches!(t, Type::Void | Type::Never)
            && let Some(tail @ Value::Drop(_)) = l.last_mut()
            && let Value::Drop(inner) = std::mem::replace(tail, Value::Null)
        {
            *tail = *inner;
        }
        if matches!(t, Type::RefVar(_))
            && !(context == "return from block"
                && self.context != u32::MAX
                && self.data.def(self.context).returned_ref
                && matches!(
                    self.data.def(self.context).returned().base(),
                    Type::RefVar(_)
                ))
        {
            let mut code = l.pop().unwrap().clone();
            self.un_ref(&mut t, &mut code);
            l.push(code);
        }
        // T1.7: check for null assigned to `integer not null` tuple elements in the
        // last expression of the block (the implicit return value).
        // After emitting the error, update the type to remove Null elements so that
        // type-conversion validation does not produce a redundant type-mismatch error.
        if !self.first_pass
            && !l.is_empty()
            && let Type::Tuple(expected) = result
            && let Type::Tuple(t_elems) = &t
        {
            let expected = expected.clone();
            let t_elems = t_elems.clone();
            let mut fixed = false;
            let new_elems: Vec<Type> = t_elems
                .iter()
                .zip(expected.iter())
                .map(|(te, ex)| {
                    if matches!(te, Type::Null)
                        && matches!(ex, Type::Integer(IntegerSpec { not_null: true, .. }))
                    {
                        fixed = true;
                        ex.clone()
                    } else {
                        te.clone()
                    }
                })
                .collect();
            if fixed && let Some(Value::Tuple(elems)) = l.last_mut() {
                let expected = expected.clone();
                for (elem_val, elem_tp) in elems.iter_mut().zip(expected.iter()) {
                    if matches!(elem_val, Value::Null)
                        && matches!(elem_tp, Type::Integer(IntegerSpec { not_null: true, .. }))
                    {
                        specific!(
                            &mut self.lexer,
                            &last_expr_peek,
                            Level::Error,
                            "cannot assign null to 'integer not null' element"
                        );
                        *elem_val = Value::Call(self.data.def_nr("OpConvIntFromNull"), vec![]);
                    }
                }
                t = Type::Tuple(new_elems);
            }
        }
        // Plan-07 phase 4d.2 — defensive-check flow-analysis.  When
        // a fault-prone op's result is assigned to a variable AND
        // the immediately-following sibling is an `if` whose
        // condition mentions that variable, the user has written
        // defensive code (`if x != null { … }`, `if x { … }`,
        // `if x > 10 { … }`, etc.) — swap the source op to its
        // Nullable peer at COMPILE TIME so neither runtime path
        // (production log + continue, OR development halt + render)
        // fires.  Both modes get the same silent-sentinel behaviour
        // because the Nullable peer never calls `s.raise`.
        //
        // Both `if x != null` and bare `if x` (truthy check) are
        // accepted; loft's `if x` lowers to a Reference→Boolean
        // conversion that's `false` for null DbRef / 0 / null int —
        // exactly the defensive shape we want to honor.  An over-
        // broad test like `if x > 10` also counts: any mention of
        // `Var(x)` in the if condition signals defensive intent.
        //
        // Single-block, single-step lookahead: covers the canonical
        // pattern.  Cross-function defenses or many-statement gaps
        // fall through to the raising peer + log path; phase 4e's
        // compile-time warning will nudge those toward the
        // recognised defenses.
        if !self.first_pass {
            self.rewrite_defended_fault_sites(&mut l);
        }
        // @PLN85 text-return analysis framework (SHADOW) — classify the raw tail
        // and print the verdict, WITHOUT changing codegen.  Verified beside the
        // tests via the corpus (framework/corpus.loft).  Fires on the codegen
        // pass for a text/`text?` return tail.
        if !self.first_pass
            && context == "return from block"
            && matches!(result.base(), Type::Text(_) | Type::Tuple(_))
            && let Some(path) =
                crate::env_once!(@value Option<String>, std::env::var("LOFT_TRA_DUMP").ok())
            && let Some(tail) = l.last()
        {
            let verdict = self.classify_text_return(tail, &l);
            let fname = self.data.def(self.context).original_name();
            // Append to the dump FILE (open+write+close per line, flushed on
            // drop) — a deterministic channel: loft's `eprintln!` stderr races
            // with `process::exit` and truncates unreliably.
            use std::io::Write;
            if let Ok(mut f) = crate::file_access::open_with(
                path,
                std::fs::OpenOptions::new().create(true).append(true),
            ) {
                let _ = writeln!(f, "TRA {fname} => {}", verdict.label());
            }
        }
        // @PLN85 attempt 2d (text-tail-return-leak.md) — a text-returning fn whose
        // TAIL is a bare NATIVE text-dest CALL delivers a fresh owned text with no
        // promotable var, so it falls to the leaking owned-text `__ret_N` copy (and
        // the `-> text?` UAF).  Bind it to a synthetic local FLAT — two SIBLING ops
        // `Set(__tret, call); Var(__tret)` — so `block_result`'s existing var-tail
        // `text_return` promotes `__tret` to a hidden `&text` caller buffer and the
        // call dest-passes into it (no owned-text copy), matching the proven-clean
        // `t = call(); t` rebind (every native text-dest fn 0-leak).
        //
        // Driven by the analysis framework's verdict (`classify_text_return`):
        // one selector replaces the stacked per-shape predicates (native / view
        // of a local composite / user call / if-match owned arm).
        //
        // Fires in BOTH passes so the hidden `&text` buffer lands in the fn
        // SIGNATURE on pass 1 — every call site, INCLUDING a forward reference
        // compiled earlier in pass 2, then sees the promoted ABI.  (Pass-2-only
        // promotion was the "Too few parameters on n_<fn>" regression class: the
        // buffer was added after a forward-ref caller had already emitted its
        // call.)  On pass 2 the `__tret` name is already an attribute, so
        // `text_return`'s `Attr` arm re-applies `RefVar` to the var — the
        // double-classify 2d avoided by staying pass-2-only.
        // Exclude the debugger/REPL's throwaway `replmain_*` eval fns: the
        // frame-reenter eval path (`eval_frame_reenter`) expects an OWNED-text
        // return (it reads the value straight back / serialises with `.to_json()`
        // that survives frame teardown), NOT a hidden `&text` buffer — so
        // promoting one leaves the eval caller passing no buffer and the callee
        // reading an undefined arg slot (SIGSEGV in `rpc_eval_*`).  A run-once
        // eval fn gains nothing from the leak-opt anyway.
        let do_tret_bind = context == "return from block"
            && !self.data.def(self.context).returned_ref
            && matches!(result.base(), Type::Text(_))
            && !self.data.def(self.context).is_reentered_eval()
            && l.last().is_some_and(|tail| self.tret_bind_ok(tail, &l))
            // Pass-stability gate.  `do_tret_bind` promotes `__tret` to a hidden
            // `&text` SIGNATURE buffer, so it MUST fire IDENTICALLY on both passes
            // — a pass-2-only promotion grows the ABI after a forward-ref caller
            // already emitted its call, crashing it ("Too few parameters",
            // codegen.rs:272 / the H5 two-pass-contract assert).  `classify_text_
            // return` is not pass-stable for every tail: a fn-ref call (`f(x)` →
            // `CallRef` only after pass-2 lowering) and a local vector INDEX
            // (`tv[0]` → `OpGetText`-of-local only after pass-2 lowering) read as
            // `Plain`/`Borrow` on pass 1 but `Owned(FnRefCall)`/`Owned(ViewOfLocal)`
            // on pass 2 — whereas a field view (`res.name`) is `OpGetText`-of-local
            // on BOTH passes and stays stable.  Rather than enumerate which tail
            // shapes lower stably, make pass 2 FOLLOW pass 1: promote on pass 2
            // only if pass 1 already minted the `__tret` attribute.  (Pass 1 always
            // evaluates the verdict directly; the attr it mints persists into pass
            // 2, so a genuinely pass-stable tail like `res.name` still promotes on
            // both passes.)
            && (self.first_pass
                || self.def_has_tret_attr()
                || self.force_tret.contains(&self.context)
                || self.lambda_text_buffer_var().is_some());
        if do_tret_bind {
            let tv = self.create_unique("__tret", &Type::Text(Deps::none()));
            if tv != u16::MAX {
                let last = l.len() - 1;
                // The same move as the accumulator below: a lambda that already holds its
                // buffer keeps `__tret` a local and delivers through the buffer.
                let ret = match self.lambda_text_buffer_var() {
                    Some(buf) if buf != tv => buf,
                    _ => tv,
                };
                if matches!(l[last].unspan(), Value::Return(_)) {
                    // explicit `return <call>` → `Set(__tret, call); return __tret`
                    let call =
                        std::mem::replace(&mut l[last], Value::Return(Box::new(Value::Var(ret))));
                    l.insert(last, crate::data::v_set(tv, Self::peel_to_inner_call(call)));
                } else {
                    // bare `<call>` tail → `Set(__tret, call); __tret`
                    let call = std::mem::replace(&mut l[last], Value::Var(ret));
                    l.insert(last, crate::data::v_set(tv, call));
                }
                if ret != tv {
                    let last = l.len() - 1;
                    l.insert(last, crate::data::v_set(ret, Value::Var(tv)));
                }
                t = Type::Text(Deps::frame1(ret));
            }
        }
        // @PLN85 unified fix — a value-yielding `if`/`match` text tail (match
        // lowers to nested `If`).  Do NOT bind the whole `if` as one value
        // (`__tret = (if{a}else{b})`) — native rejects mixed arm Rust types
        // (533/534).  Instead materialise PER-ARM into a text
        // accumulator: push `Set(__acc, <arm tail>)` into each arm and return
        // `__acc`.  Each arm becomes an independent buffer-write of uniform type
        // (native-safe) and `text_return` promotes `__acc` (BuiltLocal) to the
        // caller `&text` buffer (leak-free) — the proven `acc = ""; if c { acc =
        // … } else { acc = … }; acc` shape.  This is the text analogue of the
        // vector `materialize_vector_arms_into` per-arm delivery.
        //
        // Forward-ref-SAFE: an `if` is structurally an `If` on both passes.
        // Gated on BOTH arms YIELDING a text value (not a guard `if c { return
        // … }` — that would suppress the missing-return diagnostic).
        //
        // NULLABILITY DOES NOT GATE THIS PROMOTION — it is reported instead.
        //
        // The accumulator writes each arm into the caller's text buffer, and it retypes the
        // tail as the accumulator, so a `(N-Store)` check downstream then compares two
        // non-null types and stays silent.  Declining to promote is what used to keep that
        // diagnostic for a nullable tail in a `-> text` function, and it cost the program its
        // `--native` build: with no accumulator each arm stays `&*(callee(…))`, a borrow of
        // the `Str` temporary its callee returned and dead at the arm's `}` (and a mismatch
        // once the arms' Rust representations also disagree), while the interpreter ran it.
        //
        // `@FR-N-Store` does not leave that open: storing `e:τ?` into a non-null `τ` slot is a
        // WARNING that "compiles + runs, the slot holds null" wherever the null is
        // representable-and-distinct, which `text` is (types.md's per-type table); only the
        // narrow integer widths error, where the sentinel collides with a real value.  So the
        // store is reported below from the tail's OWN type, BEFORE the rewrite erases it, and
        // the promotion proceeds — a diagnostic describes the SOURCE program, and which
        // lowering the compiler picks for it cannot decide whether the program is diagnosed.
        //
        // Both earlier keyings failed for the same reason: one tail type was answering two
        // questions.  Keying on the TAIL excluded a `-> text?` tail from per-arm delivery too,
        // so the whole `match` compiled as ONE Rust expression whose arms must unify — a
        // buffered call yields `Str` where a formatted string yields `&String`, a
        // mismatch.  Keying on the DECLARED RETURN restored that and left this case refused.
        // Neither is needed once the report no longer rides on the gate.
        let nullable_into_nonnull =
            !matches!(result, Type::Optional(_)) && matches!(t, Type::Optional(_));
        let do_if_acc = !do_tret_bind
            && context == "return from block"
            && !self.data.def(self.context).returned_ref
            && matches!(result.base(), Type::Text(_))
            && !self.data.def(self.context).is_reentered_eval()
            && l.last().is_some_and(Self::if_tail_yields_text)
            // Pass-stability gate — the same one `do_tret_bind` carries above, for the same
            // reason and by the same means.  This promotion grows a hidden `&text`
            // SIGNATURE parameter (`text_return` promotes `__acc`), so a pass-2-only
            // verdict moves the ABI after pass 1 fixed it: `ownership.md`'s *"a verdict
            // that differed across passes would move the hidden buffer argument between
            // them"*, which the H5 two-pass contract turns into a fatal abort.
            //
            // The unstable term is the tail's INFERRED type just above.  Measured
            // (loft#1099): `fn f(k) -> text { a = "ab"; match k { -1 => null, _ => a } }`
            // reads `t = Optional(Text)` on pass 1 and `Text` on pass 2 from IR that is
            // byte-identical on both, so the accumulator was minted on pass 2 alone and
            // every such program aborted the compiler.  Rather than enumerate which tails
            // infer stably, make pass 2 FOLLOW pass 1: promote on pass 2 only where pass 1
            // already minted the `__acc` attribute.  Pass 1 evaluates the verdict directly
            // and the attribute it mints persists, so a stable tail still promotes twice.
            && (self.first_pass
                || self.def_has_acc_attr()
                || self.lambda_text_buffer_var().is_some());
        // `LOFT_DBG_ACC=1` — one line per pass per text-returning function, printing every
        // term of the gate above.  Two lines for one function that differ in one term alone
        // are how a non-pass-stable term shows itself.  Read them in PAIRS; a single line
        // says nothing about stability.
        if crate::env_once!(std::env::var_os("LOFT_DBG_ACC").is_some())
            && matches!(result.base(), Type::Text(_))
            && context == "return from block"
        {
            eprintln!(
                "[acc] fn={} pass1={} tret={} nstore={} yields={} acc_attr={} t={t:?} \
                 => {do_if_acc}",
                self.data.def(self.context).name(),
                self.first_pass,
                do_tret_bind,
                nullable_into_nonnull,
                l.last().is_some_and(Self::if_tail_yields_text),
                self.def_has_acc_attr(),
            );
        }
        if do_if_acc {
            // Report the nullable-into-non-null store from the tail's OWN type,
            // here, because the rewrite below retypes the tail as the accumulator (non-null
            // `Text`) and `block_result`'s `(N-Store)` check would then see two non-null
            // types and stay silent.
            //
            // Refusing the promotion is what USED to keep this diagnostic, and it cost the
            // program its `--native` build: each arm stayed a borrow of the `Str` temporary
            // its callee returned, which dies at the arm's `}` (and a mismatch once the arms'
            // Rust types also disagree), while the interpreter ran it.  @FR-N-Store does not
            // leave that open: for a type whose null is representable-and-distinct it is a
            // WARNING that compiles and runs, so a backend REFUSING it is a deviation and
            // not the other half of a design choice.  A diagnostic describes the SOURCE
            // program; which lowering the compiler picks for it cannot decide whether the
            // program is diagnosed.
            if nullable_into_nonnull
                && !l
                    .last()
                    .is_some_and(|tail| self.returns_a_place_that_may_be_missing(tail))
            {
                // The tail's own span, else its first token: a tail with no span (a local
                // read, an `if` the parser built) is the value, where the slot is the signature.
                let at = l
                    .last()
                    .and_then(Value::span_pos)
                    .copied()
                    .or(Some(last_expr_peek.position));
                self.n_store_violation(&t, result, "the return value", at.as_ref());
            }
            // The accumulator IS the return value, so it carries the declared
            // return's nullability. Typing it non-null while a `-> text?` tail
            // writes nullable arms through it would leave the destination
            // lying about what it holds — and a nullable-into-non-null store
            // that no diagnostic fires on is exactly the hole this rewrite
            // must not open (`@FR-N-Store`).
            let acc_type = if matches!(result, Type::Optional(_)) {
                Type::Optional(Box::new(Type::Text(Deps::none())))
            } else {
                Type::Text(Deps::none())
            };
            // A lambda carries at most ONE hidden text buffer (`holds_text_work_buf`), and
            // `parse_return` may already have taken it before this tail asks, so `text_return`
            // declines to promote this accumulator (`SkipSecondTextBuf`) and it stays a
            // local.  That is the right outcome: the scope pass delivers a returned text
            // local through the buffer the lambda holds (`free_vars`, @FR-F-Ret), staged
            // where the value reads that buffer.  What must not happen is the gate above
            // declining to accumulate at all on pass 2 — that left `return cap ?? "x"` as a
            // view of its `??` temp, one orphaned `String` per call (loft#1357).  Writing
            // the arms straight into the buffer is not an option either: `return lloc ??
            // "x"` reads the very buffer `lloc` was promoted to.
            let av = self.create_unique("__acc", &acc_type);
            if av != u16::MAX {
                let last = l.len() - 1;
                let mut tail = std::mem::replace(&mut l[last], Value::Null);
                let is_ret = matches!(tail.unspan(), Value::Return(_));
                if let Value::Return(inner) = tail {
                    tail = *inner;
                }
                Self::push_text_arms_into(&mut tail, av, &self.data);
                l[last] = tail;
                // loft#733 — introduce `av` at THIS scope, BEFORE the branch that
                // writes it. The per-arm `Set`s live INSIDE the branch, so without
                // this statement nothing introduces `av` here: codegen declares it
                // where it is first assigned — inside the `ncc` block — and the read
                // that follows the block is out of scope.
                //
                // Non-generic code hid this: `text_return` promotes `av` to the
                // hidden `&text` PARAMETER, so there is no local to misplace. A
                // generic MONOMORPH re-runs promotion in
                // `promote_monomorph_text_return`, which binds its own `__tret` and
                // promotes THAT — leaving `av` a block-local read from outside. The
                // interpreter then read an empty text (a wrong ANSWER, exit 0) and
                // native failed to compile: the accept/reject divergence in #733.
                //
                // The bind-site analogue (`push_text_arms_into`'s caller) already
                // documents this leading `Set` as load-bearing for exactly the same
                // reason; the tail promotion was missing it.
                l.insert(last, crate::data::v_set(av, Value::Text(String::new())));
                // A lambda already holding its one buffer cannot promote `av` to a second
                // (`SkipSecondTextBuf`), so `av` stays a local: move its bytes into that
                // buffer and return the buffer.  The local then takes its ordinary
                // scope-exit free.  Returning `av` itself handed up a view of a local the
                // frame never freed — one orphaned `String` per call (loft#1357).
                let ret = match self.lambda_text_buffer_var() {
                    Some(buf) if buf != av => {
                        l.push(crate::data::v_set(buf, Value::Var(av)));
                        buf
                    }
                    _ => av,
                };
                l.push(if is_ret {
                    Value::Return(Box::new(Value::Var(ret)))
                } else {
                    Value::Var(ret)
                });
                t = Type::Text(Deps::frame1(ret));
            }
        }
        // loft#1368 / `@FR-F-Ret` — a returned whole heap value is FRESH, never a view of a
        // parameter.  A function tail that is a value BRANCH hands back each arm's own borrow
        // (`fn pick(p, q, …) -> Node["p", "q"]?`), and a caller can witness only ONE of them,
        // so the arm that borrowed the OTHER source was adopted and a write through the result
        // reached the caller's argument — on both backends, silently.
        //
        // Bind the branch to a local FIRST, which is exactly the workaround the issue
        // documents (`r: Node = if first { p } else { q }; r`) and which works because a bind
        // COPIES each arm through its own temp (`@FR-B-Copy`, its join-arm lift).
        // Writing it here means every `-> S` / `-> S?` return gets it, not only the ones whose
        // author knew to.  The scope pass then sees an ordinary local return, which is the
        // shape its machinery is already correct for.
        // Not in a generic TEMPLATE: its body is cloned into each monomorph, and a local
        // minted here reaches codegen in the clone with no slot (`__ret_join[65535]`).  The
        // monomorph is parsed as an ordinary function and takes the rewrite there, which is
        // where the concrete return type is known anyway.
        let in_generic_template = self.context != u32::MAX
            && matches!(self.data.def(self.context).def_type(), DefType::Generic);
        // @PLN239 P2 S5, `@FR-F-Ret` — a `??` tail whose subject is the return buffer itself
        // (`palt(p) ?? p`: pass 1 renamed the `??` temp onto it) answers the buffer on its present
        // arm, and only its default arm can hand up something else.  That arm is copied into the
        // buffer where it stands — the buffer has just tested absent there, so the copy needs no
        // store test — and the tail then answers the buffer on both arms.  Bound whole instead
        // (below), the join was copied into the buffer under `OpDistinctStore(join, buffer)`,
        // a test of which arm ran.  `LOFT_NO_NCC_ARM_COPY=1` binds it whole.
        if !self.first_pass
            && !in_generic_template
            && context == "return from block"
            && !self.data.def(self.context).returned_ref
            && !crate::env_once!(std::env::var_os("LOFT_NO_NCC_ARM_COPY").is_some())
            && let Type::Reference(td, _) | Type::Enum(td, true, _) = result.base()
        {
            let td = *td;
            let tests = PresenceTests {
                conv: self.data.def_nr("OpConvBoolFromRef"),
                not: self.data.def_nr("OpNot"),
                is_null: self.data.def_nr("OpRefIsNull"),
            };
            if let Some(last) = l.last_mut()
                && let Some(x) = ncc_present_subject(last, &tests)
                && self.is_promoted_buffer(x)
                && let Some(f) = ncc_default_arm_of_buffer(last, x, &tests)
            {
                self.state_route("block_result=ncc-arm-copy");
                let outer = std::mem::replace(&mut self.ret_buffer_tested_absent, true);
                self.materialize_return_into(td, f, x);
                self.ret_buffer_tested_absent = outer;
            }
        }
        if !self.first_pass
            && !in_generic_template
            && context == "return from block"
            && !self.data.def(self.context).returned_ref
            && matches!(
                result.base(),
                Type::Reference(_, _) | Type::Enum(_, true, _)
            )
            && self.tail_is_borrowing_branch(&l)
        {
            let last = l.len() - 1;
            let tmp = self.create_unique("__ret_join", result);
            self.vars.defined(tmp);
            let branch = std::mem::replace(&mut l[last], Value::Null);
            l[last] = crate::data::v_set(tmp, branch);
            l.push(Value::Var(tmp));
            t = result.clone();
        }
        // Only a body's own tail is a return site; a loop body's or an arm's last statement
        // is not, and is read as part of the statement that holds it.
        if context == "return from block" {
            self.ret_site_reads(tail_at, tail_mark);
        }
        if self.block_tail_empty_literal && self.refuses_empty_vector(result) {
            t = Type::Never;
        }
        t = self.block_result(context, result, &t, &mut l, &last_expr_peek.position);
        self.ret_site_unsettled = false;
        // @PLN25/#585: drop any guard-clause fall-through narrowing this block introduced — the
        // proof does not escape the block (see `nn_base` above).
        self.narrowed_non_null.truncate(nn_base);
        self.index_bounded.truncate(ib_base);
        self.divisor_nonzero.truncate(dz_base);
        self.math_sign_proven.truncate(ms_base);
        self.variant_proven.truncate(vp_base);
        for (name, old) in block_capture_aliases.into_iter().rev() {
            if let Some(old_nr) = old {
                self.vars.set_name(VarName::written(&name), old_nr);
            } else {
                self.vars.remove_name(VarName::written(&name));
            }
        }
        // @PLN187 — a block's value carries its last expression's fact.
        if self.abstract_on() {
            self.operand_fact = last_fact.clone();
            self.produced = Some(last_fact);
        }
        *val = v_block(l, t.clone(), "block");
        t
    }

    pub(crate) fn un_ref(&mut self, t: &mut Type, code: &mut Value) {
        if let Type::RefVar(tp) = t.clone() {
            self.convert(code, t, &tp);
            *t = *tp;
            for on in t.depend() {
                *t = t.depending(on);
            }
        }
    }

    pub(crate) fn move_insert_elements(l: &mut Vec<Value>, elms: Vec<Value>) {
        for el in elms {
            if let Value::Insert(ls) = el {
                Self::move_insert_elements(l, ls);
            } else {
                l.push(el);
            }
        }
    }

    pub(crate) fn for_type(&mut self, in_type: &Type) -> Type {
        // unwrap &vector<T> so the element type resolves correctly.
        if let Type::RefVar(inner) = in_type {
            return self.for_type(inner);
        }
        // …and peel `τ?` for the same reason (@PLN25's dn1 audit named this site and
        // prescribed exactly this: *"`for x in nullable` misses Text/Integer arms"*).
        //
        // The ELEMENT type of a nullable collection is its element type; the `?` is a fact
        // about the collection, not about what it holds.  Left unpeeled, every arm below
        // missed and the fall-through reported *"Unknown in expression type vector<T>?"* —
        // a second error for one mistake, and the unhelpful one of the two, since
        // `Parser::iterator` already refuses the loop by naming the `?` and the discharge
        // that clears it.  Peeling does not make the loop legal: there is no `τ? ⤳ τ`
        // ([types.md](../../doc/claude/formal/types.md) N-Coal / N-Default), so the refusal
        // still stands — it just stands alone.
        if let Type::Optional(inner) = in_type {
            return self.for_type(inner);
        }
        if let Type::Vector(t_nr, dep) = &in_type {
            // A struct-enum element stays the ENUM for the loop variable, as an index read
            // (`x = v[i]`) and a `vector<E?>` loop variable keep it.  Not `Reference(E)` for a
            // hand-written enum: that record spelling of the same value is one the null tests,
            // the `E?` parameter and the variant join of a `??` default do not recognise, so
            // `for e in v` would refuse `f(e)` into an `E?` parameter and `e ?? Variant {…}`,
            // and read an absent element as present.  Variant field
            // access, narrowing, captures, `match` and writes through the variable answer
            // the same in either spelling.
            let mut t = *t_nr.clone();
            // P189b: vector elements that are tuples live as inline bytes
            // in the vector record.  Iteration yields a 12-byte DbRef
            // pointing at those bytes; treat the loop var as a reference
            // to the synthetic `__tuple<...>` struct so per-element loads
            // happen through `OpVarRef` + `OpGet*(offset)` rather than the
            // stack-tuple `OpTupleGet` which would read DbRef bytes as
            // garbage integers.  parse_part recognises the def-name prefix
            // `__tuple<` and routes `.0` / `.1` to TupleGet IR.
            if let Type::Tuple(ref elems) = t {
                let elems_clone = elems.clone();
                let tuple_d = self.data.tuple_def(&mut self.lexer, &elems_clone);
                // No record while a member is a forward stub (pass 1): the bare tuple stays,
                // and pass 2 — with the member declared — builds the reference.
                if tuple_d != u32::MAX {
                    t = Type::Reference(tuple_d, Deps::none());
                }
            }
            for d in dep {
                t = t.depending(*d);
            }
            self.element_type(t)
        } else if let Type::Sorted(dnr, _, dep)
        | Type::Index(dnr, _, dep)
        | Type::Hash(dnr, _, dep)
        | Type::Radix(dnr, _, dep)
        | Type::Trie(dnr, _, dep) = &in_type
        {
            // C60 path 2c piece 2: hash iteration yields `reference<T>`,
            // same shape as Sorted/Index.  This is the parser-side
            // prerequisite before fill_iter (src/parser/fields.rs:599)
            // can flip the hash arm to `on = 4`.  Without this, for-loop
            // body parsing sees `e` as Type::Null and field access on
            // `e.name` fails with "Unknown type null".
            //
            // @PLN25 E2 — a synth `__nullable<S>` element keeps `Enum(.., true)`
            // so the loop body's field access unwraps through `Some` (mirrors
            // the Vector arm above and the `index_type` lookup path); without
            // it `e.field` errors "Unknown field __nullable<S>.field" because
            // the enum itself carries no payload field.  Inert gate-off (no
            // keyed element type is ever a `__nullable<` enum).
            if self.data.def(*dnr).name.starts_with("__nullable<") {
                Type::Enum(*dnr, true, dep.clone())
            } else {
                Type::Reference(*dnr, dep.clone())
            }
        } else if let Type::Iterator(i_tp, ..) = &in_type {
            if **i_tp == Type::Null {
                self.count_type()
            } else {
                *i_tp.clone()
            }
        } else if let Type::Text(_) = in_type {
            Type::Character
        } else if let Type::Reference(_, _) | Type::Integer(_) | Type::Enum(_, true, _) = in_type {
            // I13: check for custom iterator protocol before falling back.
            let next_d_nr =
                self.data
                    .find_fn(u16::MAX, &crate::data::Data::op_key("next"), in_type);
            // Only an `operator next` drives `for` (`@FR-Op-Mark`); the refusal is the
            // iteration's (`parse_for_iter_setup`).
            if next_d_nr != u32::MAX && self.data.def(next_d_nr).operator_form() {
                let item = self.data.def(next_d_nr).returned().clone();
                // @PLN102 D1 — `next(self) -> Item?` uses null as the iteration TERMINATOR: the
                // loop stops the moment `next` yields null, so the body only ever binds a present
                // value. Type the loop variable as the non-null `Item`, not `Item?` — otherwise
                // N-Prop would spuriously nullify `sum += x` on a value that is never null here.
                // The null-check that ends the loop is structural (`parse_for_iter_setup`), so
                // peeling the marker does not disturb termination.
                //
                // loft#2850 — `next`'s declared deps are ATTRIBUTE indices of `next` (a heap
                // item names its hidden buffer); read in this frame they named whichever local
                // held that number.  The loop variable is typed before the step call exists, so
                // it takes no deps here: the bind from that call says what the item borrows.
                let item = match item {
                    Type::Optional(inner) => *inner,
                    other => other,
                };
                return if item.carries_deps() {
                    item.without_deps()
                } else {
                    item
                };
            }
            in_type.clone()
        } else if !self.first_pass {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Unknown in expression type {}",
                in_type.source_name(&self.data)
            );
            Type::Null
        } else {
            // First pass, iterable type not yet resolved — a forward or
            // cross-package reference whose definition registers later in the
            // recursion (#375: a dependency imported at a high source number is
            // parsed AFTER the importing package on pass 1).  Return Unknown,
            // not Null, so downstream field/method access on the loop variable
            // routes through the existing `Type::Unknown` defer-guard in
            // `field()` and DEFERS to pass 2, instead of hard-erroring
            // "Unknown type null" — which would abort pass 1 before the
            // dependency's definitions are registered, leaving pass 2 (which
            // would resolve cleanly) unreachable.
            Type::Unknown(0)
        }
    }
}

/// Is `name` the wrapper block a `match` lowering puts around its arm chain — the subject's
/// binding, a slice's scaffolding, a stream's materialise — so that a pass asking
/// about the match's VALUE looks through it to the chain?  One list, beside every lowering that
/// names one: `parse_match_inner` (`match`), `parse_scalar_match` (`scalar_match`),
/// `parse_vector_match` (`vector_match`), the struct, tuple, stream and cursor matches.
pub(super) fn is_match_wrapper(name: &str) -> bool {
    matches!(
        name,
        "match"
            | "scalar_match"
            | "vector_match"
            | "struct_match"
            | "tuple_match"
            | "stream match"
            | "cursor match"
    )
}

/// The tests an `||` chain is made of — `a || b` lowers to `if a { true } else { b }` — or the
/// test itself: what a guard clause's fall-through proves false, one by one (`@FR-N-Guard`).
fn disjuncts(test: &Value) -> Vec<&Value> {
    match test.unspan() {
        Value::If(a, t, b) if matches!(t.unspan(), Value::Boolean(true)) => {
            let mut out = disjuncts(a);
            out.extend(disjuncts(b));
            out
        }
        _ => vec![test],
    }
}

/// The operators a presence test is spelled with, by definition number.
struct PresenceTests {
    conv: u32,
    not: u32,
    is_null: u32,
}

/// @PLN239 P2 S5 — the default arm of a `??` block (`ncc`) whose subject is the return buffer
/// `w`: `{ w = <call>; if OpConvBoolFromRef(w) w else <default> }`.  `None` for any other shape.
#[expect(
    clippy::many_single_char_names,
    reason = "IR walk in the plan's notation: f holder, g closure, o owner, c capture, v value"
)]
fn ncc_default_arm_of_buffer<'a>(
    tail: &'a mut Value,
    w: u16,
    tests: &PresenceTests,
) -> Option<&'a mut Value> {
    let Value::Block(bl) = tail.unspan_mut() else {
        return None;
    };
    if bl.name != "ncc" {
        return None;
    }
    let Value::If(c, t, f) = bl.operators.last_mut()?.unspan_mut() else {
        return None;
    };
    let is_w = |v: &Value| matches!(v.unspan(), Value::Var(x) if *x == w);
    let tested = match c.unspan() {
        Value::Call(d, a) if *d == tests.conv && a.len() == 1 => is_w(&a[0]),
        Value::Call(d, a) if *d == tests.not && a.len() == 1 => {
            matches!(a[0].unspan(), Value::Call(n, b) if *n == tests.is_null && b.len() == 1 && is_w(&b[0]))
        }
        _ => false,
    };
    (tested && is_w(t)).then_some(&mut **f)
}

/// The local a `??` block (`ncc`) tests and answers on its present arm:
/// `{ …; if OpConvBoolFromRef(x) x else … }` answers `Some(x)`.
fn ncc_present_subject(tail: &Value, tests: &PresenceTests) -> Option<u16> {
    let Value::Block(bl) = tail.unspan() else {
        return None;
    };
    if bl.name != "ncc" {
        return None;
    }
    let Value::If(_, t, _) = bl.operators.last()?.unspan() else {
        return None;
    };
    let Value::Var(x) = t.unspan() else {
        return None;
    };
    let mut probe = tail.clone();
    ncc_default_arm_of_buffer(&mut probe, *x, tests).map(|_| *x)
}

/// `LOFT_NO_VIEW_RETURN_COPY=1` (`@FR-R-Switch`) — an instance's collection return reads a whole
/// record bind as a view and hands a projection leaf up uncopied, as before P4-D25: the first
/// bisect step for a generic return that reads freed or foreign data.
pub(crate) fn view_return_copy_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_VIEW_RETURN_COPY").is_some())
}

/// Does a discarded statement value hold a FRESH value on every path — `(H-Move)`'s first
/// position: a call result, a constructor, a literal — so binding it moves nothing the function
/// already holds?  A variable, a parameter or a member read (`x;`, `p;`, `w.d;`, `v[0];`) is
/// not: bound, the first would MOVE and be spent, the second COPY and be refused, the rest
/// stay views that release nothing — and none of them dies at this statement anyway, its owner
/// does.  A variable the value's own blocks set from a fresh value is fresh (`a ?? b` binds its
/// subject and its fallback that way).  So a shape not named here answers no, and keeps the
/// plain `drop` (loft#2861).
pub(super) fn discards_a_fresh_value(v: &Value, data: &crate::data::Data) -> bool {
    fresh_on_every_path(v, data, &mut Vec::new())
}

fn fresh_on_every_path(v: &Value, data: &crate::data::Data, set_fresh: &mut Vec<u16>) -> bool {
    match v.unspan() {
        Value::Call(d, _) => !crate::use_analysis::is_projection_op(data, *d),
        // A function value answers a store of its own (loft#2984).
        Value::CallRef(..) => crate::keys::binds_in_arms(),
        Value::Var(x) => set_fresh.contains(x),
        Value::Block(bl) if bl.name == "Object" => true,
        Value::Block(_) | Value::Insert(_) => {
            let ops = match v.unspan() {
                Value::Block(bl) => &bl.operators,
                Value::Insert(ops) => ops,
                _ => unreachable!(),
            };
            let Some((tail, head)) = ops.split_last() else {
                return false;
            };
            for op in head {
                if let Value::Set(x, val) = op.unspan() {
                    if fresh_on_every_path(val, data, set_fresh) {
                        set_fresh.push(*x);
                    } else {
                        set_fresh.retain(|y| y != x);
                    }
                }
            }
            fresh_on_every_path(tail, data, set_fresh)
        }
        Value::If(_, then, other) => {
            fresh_on_every_path(then, data, set_fresh)
                && (matches!(other.unspan(), Value::Null)
                    || fresh_on_every_path(other, data, set_fresh))
        }
        _ => false,
    }
}

/// The body half of [`Parser::callee_forwards_foreign_store`]: does `d_nr`'s tail hand back a
/// store its callee delivered itself, never one built into the buffer it was handed?  `false`
/// for a function whose body is not here.
pub(crate) fn forwards_foreign_store(data: &crate::data::Data, d_nr: u32) -> bool {
    data.trace_row_read(d_nr, "code", "forwards_foreign_store");
    let def = data.def(d_nr);
    if *def.code() == Value::Null {
        return false; // unparsed / native stub — assume it consumes.
    }
    fn tail_forwards(node: &Value, data: &crate::data::Data) -> bool {
        match node.unspan() {
            Value::Call(d, _) => {
                Parser::collect_hidden_ref_args(node, data).is_empty()
                    && matches!(
                        data.def(*d).returned(),
                        Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                    )
            }
            Value::Block(bl) => bl.operators.last().is_some_and(|o| tail_forwards(o, data)),
            Value::Insert(ops) => ops.last().is_some_and(|o| tail_forwards(o, data)),
            Value::Return(inner) => tail_forwards(inner, data),
            _ => false,
        }
    }
    tail_forwards(def.code(), data)
}

/// `LOFT_NO_VALUE_CALL_ARM_COPY=1` — a branch arm calling through a function value in a
/// vector-answering body is returned as it stands, not copied into the return buffer.
pub(super) fn value_call_arm_copy_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_NO_VALUE_CALL_ARM_COPY").is_some())
}
