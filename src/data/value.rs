// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, the nodes

//! [`Value`], the node a program's code is a tree of, with its [`Block`], the walks over the tree,
//! and the constructors of the nodes many passes build (null, a default, a set, an `if`, a block).

use super::{Data, Position, Type};
use crate::keys::Key;
use std::fmt::Debug;

#[derive(Debug, PartialEq, Clone)]
pub struct Block {
    pub name: &'static str,
    pub operators: Vec<Value>,
    pub result: Type,
    pub scope: u16,
    /// Bytes to pre-claim for small variables (≤ 8 B) at block entry via `OpReserveFrame`.
    /// Computed by `assign_slots`; 0 until then.
    pub var_size: u16,
}

/// A value that can be assigned to attributes on a definition of instance
#[derive(Debug, PartialEq, Clone)]
pub enum Value {
    Null,
    /// Line number inside the source file
    Line(u32),
    /// Source span wrapper (plan-07 phase 1, decision A).
    /// Wraps a single fault-prone IR node with its source `Position`.
    /// Walkers should treat this as a transparent passthrough that
    /// updates the walker's `current_span` so diagnostics raised
    /// while recursing into `inner` carry the correct file:line:col.
    /// Codegen mirrors the entry pc into `Definition.source_spans`
    /// so phase 3's pc→span lookup can run.
    ///
    /// Both `Position` and the inner `Value` are heap-boxed together
    /// to keep `size_of::<Value>()` at 32 bytes — `Position` carries a
    /// `String` and would otherwise grow the enum by 8 bytes,
    /// affecting every `Vec<Value>` allocation in the IR.
    Span(Box<(Position, Value)>),
    Int(i32),
    /// Enum value and database type
    Enum(u8, u16),
    Boolean(bool),
    /// A range
    Float(f64),
    Long(i64),
    Single(f32),
    Text(String),
    /// Call an outside routine with values.
    Call(u32, Vec<Value>),
    /// Call a function through a runtime function reference stored in a local variable.
    CallRef(u16, Vec<Value>),
    /// Call a closure function that allows access to the original stack
    // CCall(Box<Value>, Vec<Value>),
    /// Block with steps and last variable claimed before it.
    Block(Box<Block>),
    /// A block that will be inserted in the outer block and thus not form its own scope.
    /// A block that will be inserted in the outer block and thus not form its own scope.
    Insert(Vec<Value>),
    /// Read variable or parameter from stack (nr relative to current function start).
    Var(u16),
    /// Set a variable with an expressions
    Set(u16, Box<Value>),
    // / Read a variable from the closure stack instead of the current function
    // CVar(u32),
    // / Set a closure variable outside the current function
    // CSet(u32, Box<Value>),
    /// Return from a routine with optionally a Value
    Return(Box<Value>),
    /// Break out of the n-th loop
    Break(u16),
    /// Continue the n-th loop
    Continue(u16),
    /// Conditional statement
    If(Box<Value>, Box<Value>, Box<Value>),
    /// Loop through the block till Break is encountered
    Loop(Box<Block>),
    // / Closure function value with a def-nr and
    // Closure(u32, u32),
    /// Drop the returned value of a call
    Drop(Box<Value>),
    /// An iterator (name, create, next, `extra_init`)
    /// `extra_init` is `Value::Null` for non-text loops, or `v_set(index_var`, 0) for text loops.
    Iter(u16, Box<Value>, Box<Value>, Box<Value>),
    /// Key structure
    Keys(Vec<Key>),
    /// T1.2: Tuple literal — elements are evaluated left-to-right onto contiguous stack slots.
    Tuple(Vec<Value>),
    // T1.4: Read element idx of tuple variable var_nr.
    TupleGet(u16, u16),
    // T1.4: Write value to element idx of tuple variable var_nr.
    TuplePut(u16, u16, Box<Value>),
    // CO1.3c: Yield a value from a generator function.
    Yield(Box<Value>), // @F34 — coroutines / generators (yield, yield from)
    // Construct a 16-byte fn-ref on the stack: push d_nr (4B via OpConstInt)
    // then push the closure DbRef (12B via OpVarRef of clos_var_nr). No new opcode.
    FnRef(i32, u16, Box<Type>), // @F23 — function references as first-class values
    // P215: project the d_nr (i64, first 8B of slot) from a fn-ref Var.
    // Used when writing a captured non-capturing fn-ref into a 4B-int
    // field (closure record) — the source's closure DbRef is the null
    // sentinel and is dropped, so only the d_nr needs writing.
    // - Interp codegen: `OpVarInt(var_pos)` — the dispatcher
    //   (`fill.rs::var_int`) reads 8B from the slot regardless of the
    //   variable's declared type.
    // - Native codegen: `(var_<name>.0 as i64)` — projects the u32
    //   d_nr from the (u32, DbRef) tuple and widens to i64.
    FnRefDnr(u16),
    /// Parallel { arm1; arm2; } — each arm runs concurrently.
    Parallel(Vec<Value>),
    /// A "raw expression": a pre-emitted expression string a code
    /// generator would splice in verbatim.
    ///
    /// **Not produced by the parser** nor by any pass; the walkers
    /// (scopes.rs liveness, pre_eval.rs, parser passes) cover it with
    /// their catch-all `_ =>` arms.
    RawExpr(String),
}

#[allow(dead_code)]
impl Value {
    #[must_use]
    pub fn str(s: &str) -> Value {
        Value::Text(s.to_string())
    }

    /// @PLN88 keystone — turn a user integer VALUE into an IR constant with the
    /// compact-or-wide encoding: a value that fits i32 stays the compact 4-byte
    /// `Value::Int`, a larger one routes to `Value::Long` (i64) instead of silently
    /// truncating via `as i32`.  This is "i32 in the IR, outside the i64": the runtime
    /// is already i64 and every reader widens `Int` via `i64::from`, so only the
    /// CONSTRUCTION of a user value can truncate — use this at every such site
    /// (const-fold results, `float as integer`, computed bounds/defaults).
    ///
    /// Do NOT use it for compiler METADATA emitted as `Value::Int` (def / type / field
    /// numbers, sizes, line numbers, char codes): those are inherently small and stay
    /// the compact `Int` — widening them is the IR bloat @PLN88 deliberately avoids.
    /// Mirrors the lexer's `ret_number` literal selection (`src/lexer.rs`).
    #[must_use]
    pub fn int_const(v: i64) -> Value {
        match i32::try_from(v) {
            Ok(n) => Value::Int(n),
            Err(_) => Value::Long(v),
        }
    }

    #[must_use]
    pub fn is_op(&self, op: u32) -> bool {
        if let Value::Call(func, _) = self {
            return *func == op;
        }
        false
    }

    /// Plan-07 phase 1 — wrap a fault-prone IR construction with its
    /// source position.  Walkers see `Span(box (pos, inner))` and
    /// recurse into `inner` while remembering `pos` as the
    /// `current_span` for any diagnostic raised inside.  Codegen
    /// records the entry pc → pos mapping in `Definition.source_spans`
    /// (phase-1 step 1.D), which phase 3's pc→span table consumes.
    ///
    /// Caller must capture `pos` from the lexer at the *exact* token
    /// the diagnostic should point to (e.g. the `/` of a binary
    /// division), not at whatever the lexer drifted to while parsing
    /// the inner construct.
    #[must_use]
    pub fn with_span(pos: Position, inner: Value) -> Value {
        Value::Span(Box::new((pos, inner)))
    }

    /// Read a `Value::Span`'s `Position`.  Returns `None` for any
    /// other variant.  Convenience for codegen / renderer that asks
    /// "what's the span of the IR node I'm about to lower?".
    #[must_use]
    pub fn span_pos(&self) -> Option<&Position> {
        if let Value::Span(b) = self {
            Some(&b.0)
        } else {
            None
        }
    }

    /// Renumber frame variable `from` to `to` throughout this IR: every `Var`, `Set`,
    /// `CallRef`, tuple and iterator variable, and the frame deps of every block's result type.
    /// A `Call`'s first field is a definition, not a variable, and is left alone.  The caller
    /// renumbers the variable table's own type deps in tandem.
    /// The frame variables this IR names, each once, in the order a walk of it meets them —
    /// the nodes [`Self::renumber_frame_var`] renumbers.  A function's variables in this order are
    /// numbered by its code alone, whatever order its passes created them in (@PLN253 B7).
    pub fn frame_vars_in_order(&self, seen: &mut Vec<bool>, out: &mut Vec<u16>) {
        self.frame_vars_walk(seen, out, false, &[]);
    }

    /// [`Self::frame_vars_in_order`] passing over a `Set` of a value that names no variable —
    /// the null inits the scope pass puts at a body's head in variable-number order, which would
    /// number every variable by that order again: such a variable is met where the body first
    /// uses it.  A call of one of `frees` (the releases, `scopes::buffers::free_ops`) names no
    /// use either: the releases stand in an order of their own.
    pub fn frame_vars_by_use(&self, seen: &mut Vec<bool>, out: &mut Vec<u16>, frees: &[u32]) {
        self.frame_vars_walk(seen, out, true, frees);
    }

    fn names_no_var(&self) -> bool {
        !self.any_node(&mut |n| {
            matches!(
                n,
                Value::Var(_)
                    | Value::Set(..)
                    | Value::CallRef(..)
                    | Value::Iter(..)
                    | Value::TupleGet(..)
                    | Value::TuplePut(..)
                    | Value::FnRef(..)
            )
        })
    }

    fn frame_vars_walk(
        &self,
        seen: &mut Vec<bool>,
        out: &mut Vec<u16>,
        skip_inits: bool,
        frees: &[u32],
    ) {
        let mut note = |v: u16| {
            let i = v as usize;
            if i >= seen.len() {
                seen.resize(i + 1, false);
            }
            if !seen[i] {
                seen[i] = true;
                out.push(v);
            }
        };
        match self {
            Value::Var(n) => note(*n),
            Value::Set(_, inner) if skip_inits && inner.names_no_var() => {}
            Value::Call(d, _) if frees.contains(d) => {}
            Value::Set(v, inner) => {
                note(*v);
                inner.frame_vars_walk(seen, out, skip_inits, frees);
            }
            Value::CallRef(v, xs) => {
                note(*v);
                for x in xs {
                    x.frame_vars_walk(seen, out, skip_inits, frees);
                }
            }
            Value::Call(_, xs) | Value::Insert(xs) | Value::Tuple(xs) | Value::Parallel(xs) => {
                for x in xs {
                    x.frame_vars_walk(seen, out, skip_inits, frees);
                }
            }
            Value::Block(bl) | Value::Loop(bl) => {
                for op in &bl.operators {
                    op.frame_vars_walk(seen, out, skip_inits, frees);
                }
            }
            Value::If(c, t, e) => {
                c.frame_vars_walk(seen, out, skip_inits, frees);
                t.frame_vars_walk(seen, out, skip_inits, frees);
                e.frame_vars_walk(seen, out, skip_inits, frees);
            }
            Value::Return(inner) | Value::Drop(inner) | Value::Yield(inner) => {
                inner.frame_vars_walk(seen, out, skip_inits, frees);
            }
            Value::Span(b) => b.1.frame_vars_walk(seen, out, skip_inits, frees),
            Value::Iter(v, a, b, c) => {
                note(*v);
                a.frame_vars_walk(seen, out, skip_inits, frees);
                b.frame_vars_walk(seen, out, skip_inits, frees);
                c.frame_vars_walk(seen, out, skip_inits, frees);
            }
            Value::TupleGet(v, _) | Value::FnRef(_, v, _) => note(*v),
            Value::TuplePut(v, _, inner) => {
                note(*v);
                inner.frame_vars_walk(seen, out, skip_inits, frees);
            }
            _ => {}
        }
    }

    /// The result type of each block this value comes out of as its tail: the block, then its
    /// last operation, through both arms of an `if`.
    pub fn tail_results(&mut self, f: &mut dyn FnMut(&mut Type)) {
        match self {
            Value::Block(bl) => {
                f(&mut bl.result);
                if let Some(last) = bl.operators.last_mut() {
                    last.tail_results(f);
                }
            }
            Value::If(_, t, e) => {
                t.tail_results(f);
                e.tail_results(f);
            }
            Value::Insert(xs) => {
                if let Some(last) = xs.last_mut() {
                    last.tail_results(f);
                }
            }
            Value::Return(inner) => inner.tail_results(f),
            Value::Span(b) => b.1.tail_results(f),
            _ => {}
        }
    }

    /// The local the node itself names, its children apart: a walk reaches the node under a
    /// `Span` by itself, and every other node names none, or only through a child.  A function
    /// value that keeps nothing (`FnRef` at `u16::MAX`) names no local either.
    #[must_use]
    pub fn frame_var(&self) -> Option<u16> {
        match self {
            Value::FnRef(_, u16::MAX, _) => None,
            Value::Var(v)
            | Value::Set(v, _)
            | Value::CallRef(v, _)
            | Value::FnRef(_, v, _)
            | Value::FnRefDnr(v)
            | Value::TupleGet(v, _)
            | Value::TuplePut(v, _, _)
            | Value::Iter(v, ..) => Some(*v),
            _ => None,
        }
    }

    pub fn renumber_frame_var(&mut self, from: u16, to: u16) {
        match self {
            Value::Var(n) if *n == from => *n = to,
            Value::Set(v, inner) => {
                if *v == from {
                    *v = to;
                }
                inner.renumber_frame_var(from, to);
            }
            // `CallRef`'s first field is the fn-ref VARIABLE (remap it); `Call`'s is a
            // def_nr (a definition, NOT a variable — leave it). Missing the CallRef var
            // desyncs it from the swapped variable table → codegen's `generate_call_ref`
            // reads a non-`Function` slot and panics (loft-lang/loft#568 default-on).
            Value::CallRef(v, xs) => {
                if *v == from {
                    *v = to;
                }
                for x in xs {
                    x.renumber_frame_var(from, to);
                }
            }
            Value::Call(_, xs) | Value::Insert(xs) | Value::Tuple(xs) | Value::Parallel(xs) => {
                for x in xs {
                    x.renumber_frame_var(from, to);
                }
            }
            Value::Block(bl) | Value::Loop(bl) => {
                bl.result.renumber_frame_deps(from, to);
                for op in &mut bl.operators {
                    op.renumber_frame_var(from, to);
                }
            }
            Value::If(c, t, e) => {
                c.renumber_frame_var(from, to);
                t.renumber_frame_var(from, to);
                e.renumber_frame_var(from, to);
            }
            Value::Return(inner) | Value::Drop(inner) | Value::Yield(inner) => {
                inner.renumber_frame_var(from, to);
            }
            Value::Span(b) => b.1.renumber_frame_var(from, to),
            Value::Iter(v, a, b, c) => {
                if *v == from {
                    *v = to;
                }
                a.renumber_frame_var(from, to);
                b.renumber_frame_var(from, to);
                c.renumber_frame_var(from, to);
            }
            Value::TupleGet(v, _) | Value::FnRefDnr(v) => {
                if *v == from {
                    *v = to;
                }
            }
            Value::TuplePut(v, _, inner) => {
                if *v == from {
                    *v = to;
                }
                inner.renumber_frame_var(from, to);
            }
            Value::FnRef(_, v, ty) => {
                if *v == from {
                    *v = to;
                }
                ty.renumber_frame_deps(from, to);
            }
            _ => {}
        }
    }

    /// Plan-07 phase 1, step 1.B.0 — see through any number of nested
    /// `Value::Span` wrappers and return the inner non-Span node.
    ///
    /// Every second-pass site that pattern-matches a specific Value
    /// variant (`if let Value::Call(...) = code`, etc.) must call
    /// `code.unspan()` first.  Without this, the per-site wraps in
    /// 1.B.1+ silently break optimisations that rely on the unwrapped
    /// shape.  See the plan doc for the audit list.
    ///
    /// `Span` may nest in principle (e.g. a nested struct field
    /// access wrapped at multiple parser layers); the recursion
    /// flattens any depth.  In practice depth is 1.
    #[must_use]
    pub fn unspan(&self) -> &Value {
        if let Value::Span(b) = self {
            b.1.unspan()
        } else {
            self
        }
    }

    /// The variable a call through a FUNCTION VALUE goes through, where this node is one: `a(1)`, or
    /// the same call of a value read off a field or an element (`h.go(1)`, `v[0]!(1)`), which is
    /// held in a temporary of its own ahead of the call (`fn_call_tmp`).  The one question every
    /// reader of such a call asks, so that neither spelling is missed (loft#2984).
    #[must_use]
    pub fn value_call(&self) -> Option<u16> {
        match self.unspan() {
            Value::CallRef(f, _) => Some(*f),
            Value::Block(bl) if bl.name == "fn_call_tmp" => match bl.operators.last()?.unspan() {
                Value::CallRef(f, _) => Some(*f),
                _ => None,
            },
            _ => None,
        }
    }

    /// Mutable counterpart of `unspan()` — returns `&mut` to the inner
    /// non-Span node, for sites that need to rewrite the wrapped value
    /// in place (e.g. compound-assignment LHS rewrites).
    #[must_use]
    pub fn unspan_mut(&mut self) -> &mut Value {
        if let Value::Span(b) = self {
            b.1.unspan_mut()
        } else {
            self
        }
    }

    /// Pass-2 keystone (STABILITY_PASS2.md): the ONE place that knows
    /// `Value`'s tree shape.  Calls `f` once per direct child expression.
    /// Every traversal derives from this — the match is exhaustive on
    /// purpose (no wildcard), so a new `Value` variant forces a decision
    /// here and every walker inherits the edge.
    pub fn for_each_child<'a>(&'a self, f: &mut impl FnMut(&'a Value)) {
        match self {
            Value::Span(b) => f(&b.1),
            Value::Call(_, items)
            | Value::CallRef(_, items)
            | Value::Insert(items)
            | Value::Tuple(items)
            | Value::Parallel(items) => items.iter().for_each(&mut *f),
            Value::Block(bl) | Value::Loop(bl) => bl.operators.iter().for_each(&mut *f),
            Value::Set(_, inner)
            | Value::Return(inner)
            | Value::Drop(inner)
            | Value::Yield(inner)
            | Value::TuplePut(_, _, inner) => f(inner),
            Value::If(c, t, e) => {
                f(c);
                f(t);
                f(e);
            }
            Value::Iter(_, a, b, c) => {
                f(a);
                f(b);
                f(c);
            }
            // Leaves — no child expressions.
            Value::RawExpr(_)
            | Value::Null
            | Value::Line(_)
            | Value::Int(_)
            | Value::Enum(_, _)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Long(_)
            | Value::Single(_)
            | Value::Text(_)
            | Value::Var(_)
            | Value::Break(_)
            | Value::Continue(_)
            | Value::Keys(_)
            | Value::TupleGet(_, _)
            | Value::FnRef(_, _, _)
            | Value::FnRefDnr(_) => {}
        }
    }

    /// Pre-order search: does `pred` hold on this node or any descendant?
    /// `Span` wrappers are transparent — `pred` never sees them, so node
    /// predicates match on the bare variants.
    pub fn any_node<'a>(&'a self, pred: &mut impl FnMut(&'a Value) -> bool) -> bool {
        if let Value::Span(b) = self {
            return b.1.any_node(pred);
        }
        if pred(self) {
            return true;
        }
        let mut found = false;
        self.for_each_child(&mut |c| {
            if !found && c.any_node(pred) {
                found = true;
            }
        });
        found
    }

    /// Mutable twin of [`Value::for_each_child`] — the same exhaustive
    /// child-edge enumeration, kept adjacent so the two matches cannot
    /// drift (a new variant breaks both).
    pub fn for_each_child_mut(&mut self, f: &mut impl FnMut(&mut Value)) {
        match self {
            Value::Span(b) => f(&mut b.1),
            Value::Call(_, items)
            | Value::CallRef(_, items)
            | Value::Insert(items)
            | Value::Tuple(items)
            | Value::Parallel(items) => items.iter_mut().for_each(&mut *f),
            Value::Block(bl) | Value::Loop(bl) => bl.operators.iter_mut().for_each(&mut *f),
            Value::Set(_, inner)
            | Value::Return(inner)
            | Value::Drop(inner)
            | Value::Yield(inner)
            | Value::TuplePut(_, _, inner) => f(inner),
            Value::If(c, t, e) => {
                f(c);
                f(t);
                f(e);
            }
            Value::Iter(_, a, b, c) => {
                f(a);
                f(b);
                f(c);
            }
            // Leaves — no child expressions.
            Value::RawExpr(_)
            | Value::Null
            | Value::Line(_)
            | Value::Int(_)
            | Value::Enum(_, _)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Long(_)
            | Value::Single(_)
            | Value::Text(_)
            | Value::Var(_)
            | Value::Break(_)
            | Value::Continue(_)
            | Value::Keys(_)
            | Value::TupleGet(_, _)
            | Value::FnRef(_, _, _)
            | Value::FnRefDnr(_) => {}
        }
    }

    /// Pre-order mutable visitor: calls `f` on this node, then on every
    /// descendant of whatever the node is AFTER `f` ran (so a node `f`
    /// replaces wholesale gets its replacement's children visited).
    /// Unlike the read-side walkers, `f` SEES `Span` nodes (it may want to
    /// replace them); descent still enters the wrapped value.
    pub fn map_nodes(&mut self, f: &mut impl FnMut(&mut Value)) {
        f(self);
        self.for_each_child_mut(&mut |c| c.map_nodes(f));
    }

    /// Is this expression tree deeper than `limit`, every node counted — `Span` wrappers too,
    /// because the recursive passes after the parser descend through them one call each?  The
    /// descent stops at `limit`, so a tree too deep for those passes is answered with at most
    /// `limit` small frames and no allocation (the parser asks this of every body).
    #[must_use]
    pub fn deeper_than(&self, limit: usize) -> bool {
        if limit == 0 {
            return true;
        }
        let mut deeper = false;
        self.for_each_child(&mut |c| {
            if !deeper && c.deeper_than(limit - 1) {
                deeper = true;
            }
        });
        deeper
    }

    /// Pre-order visitor: calls `f` on this node and every descendant.
    /// `Span` wrappers are transparent, matching [`Value::any_node`].
    pub fn walk<'a>(&'a self, f: &mut impl FnMut(&'a Value)) {
        if let Value::Span(b) = self {
            return b.1.walk(f);
        }
        f(self);
        self.for_each_child(&mut |c| c.walk(f));
    }

    /// Does this expression read (or name) variable `v` anywhere?  The ONE
    /// reads-var predicate — it replaced `scopes::value_reads_var` and two
    /// `value_mentions_var` copies whose hand-rolled descents had drifted
    /// apart (#330's predicate hole).  Deliberately conservative: `Set` /
    /// `TuplePut` targets count, a `FnRef`'s closure work var counts, a
    /// `CallRef`'s callee var counts — every consumer fails safe on a
    /// too-wide answer (a suppressed free), never on a too-narrow one (a
    /// premature free of a store the RHS still reads).
    pub fn reads_var(&self, v: u16) -> bool {
        self.any_node(&mut |n| n.names_var_here(v))
    }

    /// Does THIS node name variable `v` — the node itself, not its subtree?
    ///
    /// The arm list is the one [`Value::reads_var`] asks over the whole subtree, and it lives
    /// here so the two cannot drift: a walk that needs to know WHERE a naming stands (under a
    /// loop, inside a particular call position) cannot use the recursive form, and writing
    /// the arms a second time is how a spelling gets missed — a `Set` names its target with
    /// no `Var` child, and so do `TupleGet`, `TuplePut`, `CallRef`, `Iter` and the two
    /// fn-ref forms.
    #[must_use]
    pub fn names_var_here(&self, v: u16) -> bool {
        self.var_named_here() == Some(v)
    }

    /// The variable THIS node names, if any — the same arm list, answered as the variable
    /// rather than asked about one, for a walk that collects every variable a subtree names.
    #[must_use]
    pub fn var_named_here(&self) -> Option<u16> {
        match self {
            Value::Var(x)
            | Value::Set(x, _)
            | Value::TupleGet(x, _)
            | Value::TuplePut(x, _, _)
            | Value::FnRefDnr(x)
            | Value::CallRef(x, _)
            | Value::Iter(x, _, _, _)
            | Value::FnRef(_, x, _) => Some(*x),
            _ => None,
        }
    }

    /// The TAIL expression of this value: descends `Span` wrappers and the
    /// last operator of `Block` / `Insert` sequences (skipping trailing
    /// `Line` position markers, which are never values).  Stops at `If` —
    /// branch policy belongs to the caller.  Pass-3 keystone: the tail
    /// walkers in scopes / emit / control each hand-rolled this descent
    /// with drifted arm sets (one missed `Insert`, two missed `Span`, none
    /// skipped `Line`).
    pub fn tail(&self) -> &Value {
        match self {
            Value::Span(b) => b.1.tail(),
            Value::Block(bl) => bl
                .operators
                .iter()
                .rev()
                .find(|v| !matches!(v.unspan(), Value::Line(_)))
                .map_or(self, Value::tail),
            Value::Insert(ops) => ops
                .iter()
                .rev()
                .find(|v| !matches!(v.unspan(), Value::Line(_)))
                .map_or(self, Value::tail),
            _ => self,
        }
    }

    /// The frame variable an accessor expression is rooted at: `Var(h)`
    /// itself, or the first argument of an accessor chain
    /// (`OpGetField(OpGetField(h, …), …)`).  `None` for shapes with no
    /// single var root (literals, fresh allocations inside blocks).
    pub fn base_var(&self) -> Option<u16> {
        match self.unspan() {
            Value::Var(v) => Some(*v),
            Value::Call(_, args) => args.first().and_then(Value::base_var),
            _ => None,
        }
    }

    /// Is this a PLACE that produces a heap `DbRef` — a variable, or an
    /// accessor chain (`OpGetField` / `OpGetVector` / `OpVectorRef`) rooted at
    /// one?  Such an expression is pure address arithmetic over a store
    /// somebody else owns: it allocates nothing and delivers into no return
    /// buffer, so its value lives only on the evaluation stack.  The `&`
    /// argument check and the loft#754 tail hoist both ask this question.
    pub fn is_place_read(&self, data: &Data) -> bool {
        match self.unspan() {
            Value::Var(_) => true,
            Value::Call(d_nr, args) => {
                let def = data.def(*d_nr);
                if def.returned_ref {
                    // @FR-B-RefType-Return — a place-returning call produces a caller DbRef.
                    return true;
                }
                let name = def.name();
                (name == "OpGetField" || name == "OpGetVector" || name == "OpVectorRef")
                    && args.first().is_some_and(|a| a.is_place_read(data))
            }
            Value::CallRef(v_nr, _) => {
                // @FR-B-RefType-Return — a call through a `fn(...) -> &T` value produces a DbRef.
                let _ = v_nr;
                false
            }
            Value::Block(bl) if bl.name == "place_ref_call" || bl.name == "place_ref_ret" => {
                Self::place_ref_call_inner(self).is_some_and(|c| c.is_place_read(data))
            }
            _ => false,
        }
    }

    /// `@FR-C-Var`, `@FR-B-Ref-Lvalue` — the receiver of a variant-guarded field access, the
    /// shape `Parser::guard_variant_receiver` puts on a receiver whose variant is not proven:
    /// `if <tag test> { recv } else { OpNullRefSentinel() }`.  Only the receiver changes, so
    /// the access is still a place: on the declaring variants it is `recv`'s field, on any
    /// other a null receiver, which reads as null and swallows a write.  `None` for every
    /// other value — an `if` whose else side is anything but the bare sentinel is a value
    /// branch, which names no single place.
    #[must_use]
    pub fn variant_guarded_receiver(&self, data: &Data) -> Option<&Value> {
        if let Value::If(_, recv, absent) = self.unspan()
            && let Value::Call(d, args) = absent.unspan()
            && args.is_empty()
            && data.def(*d).name() == "OpNullRefSentinel"
        {
            Some(recv)
        } else {
            None
        }
    }

    /// `@FR-B-RefType-Return` — the underlying `Call` or `CallRef` inside a `place_ref_call` or
    /// `place_ref_ret` block, scanning setup statements in reverse past any `slot_tag_repoint`.
    #[must_use]
    pub fn place_ref_call_inner(&self) -> Option<&Value> {
        let Value::Block(bl) = self.unspan() else {
            return None;
        };
        if (bl.name != "place_ref_call" && bl.name != "place_ref_ret") || bl.operators.len() < 2 {
            return None;
        }
        bl.operators[..bl.operators.len() - 1]
            .iter()
            .rev()
            .find_map(|op| match op.unspan() {
                Value::Set(_, c) if matches!(c.unspan(), Value::Call(..) | Value::CallRef(..)) => {
                    Some(c.unspan())
                }
                _ => None,
            })
    }

    /// @PLN87 P2.2 — the terminal/result variable of a value expression: a bare
    /// `Var`, the target of a tail `Set`, or the last non-`Line` operator of a
    /// `Block`/`Insert` (recursively, unspanning at each level).  Used to
    /// recognise a TRANSFERRED construction temp — `o = Obj{..}` lowers to a
    /// `Block` whose result is the owned `__ref_N` — at the RefVar-set site.
    /// `u16::MAX` when there is no single terminal var (the SAFE default: the
    /// caller then skips the displaced-free, never frees the wrong store).
    #[must_use]
    pub fn result_var(&self) -> u16 {
        let last_non_line = |ops: &[Value]| -> u16 {
            ops.iter()
                .rev()
                .find(|o| !matches!(o.unspan(), Value::Line(_)))
                .map_or(u16::MAX, Value::result_var)
        };
        match self.unspan() {
            Value::Var(v) => *v,
            Value::Set(v, _) => *v,
            Value::Block(bl) => last_non_line(&bl.operators),
            Value::Insert(ops) => last_non_line(ops),
            Value::Return(inner) | Value::Drop(inner) => inner.result_var(),
            _ => u16::MAX,
        }
    }
}

/// The NULL of a base type — the sentinel that reads back as `null`.
///
/// Enforces @FR-L-Null's second half: absence is a SENTINEL inside the slot's own bytes,
/// never an extra byte or a moved offset.  Each `OpConv…FromNull` is that type's sentinel
/// (`i64::MIN`, `255` for the tri-state boolean, `char::from(0)`, a null text handle), and
/// they are the same values `Stores::set_default_value_nullable` writes on the runtime
/// store-init path — so a record built by a literal and one filled by a `#read` answer the
/// question the same way.
///
/// ⚠ `Value::Null` is NOT this.  A bare `Value::Null` carries no type, so native codegen
/// renders it as unit `()` into the slot and rustc rejects the write.  The typed
/// op is what makes a null default expressible at all.
///
/// Peel `Optional` before calling: this answers for the BASE type.
///
/// Only the bases whose zero is a genuine VALUE need an op; for the rest the zero already
/// is the null, so this delegates to [`to_default`] rather than keeping a second table.
#[must_use]
pub fn to_null(tp: &Type, data: &Data) -> Value {
    let op = match tp.base() {
        Type::Integer(_) => "OpConvIntFromNull",
        Type::Float => "OpConvFloatFromNull",
        Type::Single => "OpConvSingleFromNull",
        Type::Boolean => "OpConvBoolFromNull",
        Type::Character => "OpConvCharacterFromNull",
        Type::Text(_) => "OpConvTextFromNull",
        // An enum's variants are 1-based, so 0 is its absence.
        Type::Enum(tp, _, _) => return Value::Enum(0, data.def(*tp).known_type),
        // Everything else is HANDLE-carried (a store reference, a collection), and for those
        // the zero IS the null: a 0 handle reads back as null.
        // [`to_default`] already produces that, and produces it WITHOUT allocating —
        // which is the operative difference: `OpConvRefFromNull` reserves a frame, so
        // using it here hands a nullable collection field a store nothing ever frees.
        _ => return to_default(tp, data),
    };
    Value::Call(data.def_nr(op), Vec::new())
}

/// Whether a value of type `tp` is, or holds as a member, a function that has to be named: a
/// function type has no null and no value of its own (`@FR-D-Function`).
#[must_use]
pub fn holds_bare_function(tp: &Type) -> bool {
    match tp {
        Type::Function(..) => true,
        Type::Tuple(members) => members.iter().any(holds_bare_function),
        // An optional one has null to start at.
        Type::Optional(_) => false,
        _ => false,
    }
}

/// The value a type takes when nothing chooses one — `S {}`'s omitted fields, a
/// default-initialised local, a struct literal that names only some fields.
///
/// This is `construct_default` from `formal/types.md`, and the one home for it: enforces
/// @FR-D-Scalar (every integer width, float and single are zero), @FR-D-Text (`""`),
/// @FR-D-Coll (`[]`, likewise every keyed collection), @FR-D-Enum and @FR-D-Rec (a record
/// is its fields' defaults, recursively).  [`Data::has_default`] is the twin that answers
/// whether a default EXISTS at all — @FR-D-NoRef is a refusal and lives there, not here.
///
/// Enforces @FR-D-Opt: a nullable's default IS null, so an `Optional` field with no
/// `= expr` starts at its base type's null SENTINEL via [`to_null`] — not at the base
/// type's zero, which is a VALUE for every base whose zero is not already its null.
#[must_use]
pub fn to_default(tp: &Type, data: &Data) -> Value {
    match tp {
        Type::Boolean => Value::Boolean(false),
        // @FR-D-Enum — a plain enum's default is a variant.  A struct enum's is a RECORD of its
        // variant, which only a construction site can build (`Parser::emit_variant_value`): the
        // null tag stands for the value it has not built.
        Type::Enum(tp, payload, _) => {
            let tag = match data.default_variant(*tp) {
                Some(v) if !payload => v as u8 + 1,
                _ => 0,
            };
            Value::Enum(tag, data.def(*tp).known_type)
        }
        // @FR-E-Uncomp-NN — an integer's default is its RANGE's, not a flat zero.  A
        // declared range that excludes zero made this answer a value the type does not have:
        // an omitted `integer limit(10, 20)` field held `0`, outside its own declaration.
        // `IntegerSpec::default_value` is the one home, shared with the parser's range guard
        // and the native generator (loft#1254).
        // `default_value` answers `0`, or `min` when the range lies wholly above zero — both
        // i32-representable, since `min` IS an i32 (the `max` arm cannot fire: a `u32` max is
        // never negative).  The fallback is unreachable and takes the neutral value.
        Type::Integer(spec) => Value::Int(i32::try_from(spec.default_value()).unwrap_or(0)),
        // A collection's zero is an EMPTY one, which is what a zero record number means here
        // — not an integer default, and it does not go through the range home.
        Type::Vector(_, _)
        | Type::Sorted(_, _, _)
        | Type::Index(_, _, _)
        | Type::Hash(_, _, _)
        | Type::Radix(_, _, _)
        | Type::Trie(_, _, _) => Value::Int(0),
        Type::Single => Value::Single(0.0),
        Type::Float => Value::Float(0.0),
        // @PLN116 — `character`'s zero is the NUL codepoint `'\0'`, stored (like every
        // character value) as a 4-byte `Value::Int(0)`.  Previously `character` fell to
        // the `_ => Value::Null` arm, so an omitted `character` field defaulted to `null`
        // (interpret) / `()` (native `() as u32`) instead of `'\0'` — the runtime
        // `set_default_value` (content-type 6 → codepoint 0) already produced `'\0'`, so
        // this aligns the compile-time builder with the store-init path.
        Type::Character => Value::Int(0),
        Type::Text(_) => Value::Text(String::new()),
        // Plan-06 phase 4d (P193): null fn-ref defaults are needed
        // when a struct with a fn-ref field is default-initialised.
        // `Value::FnRef(0, u16::MAX, …)` produces 8B `OpConstInt(0)`
        // + 12B null DbRef in the interpreter, and `(0_u32,
        // null_DbRef)` natively — both shapes the downstream
        // `set_field_check::Type::Function` arm reduces to a 4-byte
        // d_nr=0 storage write.
        Type::Function(..) => Value::FnRef(0, u16::MAX, Box::new(tp.clone())),
        // Plan-06 phase 4d (P193): tuple struct fields default to
        // per-element defaults so `Pair {}` with `v: (text,
        // integer)` lands as `("", 0)`.  Recurses through nested
        // tuples and other compound element types.
        Type::Tuple(elems) => Value::Tuple(elems.iter().map(|e| to_default(e, data)).collect()),
        // @FR-D-Opt — a nullable's default is its base type's null SENTINEL, which is what
        // [`to_null`] builds.  Answering the base's ZERO instead is wrong for every base
        // whose zero is a legitimate value (`integer? → 0`, `bool? → false`, `text? → ""`)
        // and right only for the ones whose zero already IS their null (enum, reference) —
        // so the old shortcut looked correct exactly where it could not be told apart.
        Type::Optional(inner) => to_null(inner, data),
        _ => Value::Null,
    }
}

#[must_use]
pub fn v_if(test: Value, t: Value, f: Value) -> Value {
    Value::If(Box::new(test), Box::new(t), Box::new(f))
}

pub fn v_set(var: u16, value: Value) -> Value {
    Value::Set(var, Box::new(value))
}

/// The name of the one-statement block `@FR-I-RangeNull`'s guard occupies in a counted range's
/// prelude: a rewrite that matches that prelude by shape steps over a block of this name.
pub const RANGE_NULL_GUARD: &str = "Range null guard";

/// The name of the block a store-viewing `text` argument is copied in at a call
/// (`@FR-F-ParamText`): the parser spells the copy, `opt::arg_copy` unwraps it where no store
/// can be written while the callee holds the text.
pub const TEXT_ARG_COPY: &str = "text argument copy";

#[must_use]
pub fn v_block(operators: Vec<Value>, result: Type, name: &'static str) -> Value {
    Value::Block(Box::new(Block {
        name,
        operators,
        result,
        scope: u16::MAX,
        var_size: 0,
    }))
}

#[must_use]
pub fn v_loop(operators: Vec<Value>, name: &'static str) -> Value {
    Value::Loop(Box::new(Block {
        name,
        operators,
        result: Type::Void,
        scope: u16::MAX,
        var_size: 0,
    }))
}

#[test]
fn value_sizes() {
    // Debugging function to validate the sizes of the variants for the Value enum.
    assert_eq!(size_of::<Value>(), 32);
    assert_eq!(size_of::<Vec<Value>>(), 24);
    assert_eq!(size_of::<Box<Value>>(), 8);
    assert_eq!(size_of::<(u8, u32)>(), 8); // Int
    assert_eq!(size_of::<(u8, u8, u16)>(), 4); // Enum
    assert_eq!(size_of::<(u8, f64)>(), 16); // Float
    assert_eq!(size_of::<(u8, String)>(), 32); // Text
    assert_eq!(size_of::<(u8, u32, Vec<Value>)>(), 32); // Call
    assert_eq!(size_of::<(u8, Box<(Vec<Value>, Type, &'static str)>)>(), 16); // Block
    assert_eq!(size_of::<(u8, u16, Box<Value>)>(), 16); // Set
    assert_eq!(size_of::<(u8, Box<Value>, Box<Value>, Box<Value>)>(), 32); // If
    assert_eq!(size_of::<(u8, Box<Value>, Box<Value>)>(), 24); // Iter
    assert_eq!(size_of::<(u8, Box<(Position, Value)>)>(), 16); // Span (plan-07 phase 1)
}

#[test]
fn span_clone_and_eq_roundtrip() {
    // Plan-07 phase 1, step 1.1 acceptance: construct a Span, clone it,
    // debug-format it, assert round-trip equality.  Span is a transparent
    // wrapper, so the cloned tree must compare equal to the original.
    let pos = Position {
        file: "x.loft".into(),
        line: 17,
        pos: 4,
    };
    let v = Value::Span(Box::new((pos, Value::Int(7))));
    let v2 = v.clone();
    assert_eq!(v, v2, "clone must be Eq");
    let dbg = format!("{v:?}");
    assert!(
        dbg.contains("x.loft") && dbg.contains("17") && dbg.contains("Int(7)"),
        "debug shows file, line, and inner: {dbg}"
    );
}

#[test]
fn span_unspan_strips_wrapper() {
    // Plan-07 phase 1, step 1.B.0 acceptance: `unspan()` returns the
    // inner non-Span node, recursing through any number of wraps.
    let pos = Position {
        file: "y.loft".into(),
        line: 3,
        pos: 7,
    };
    let inner = Value::Int(42);
    // Single wrap.
    let wrapped = Value::Span(Box::new((pos, inner.clone())));
    assert_eq!(wrapped.unspan(), &inner);
    // Doubly wrapped.
    let double = Value::Span(Box::new((pos, wrapped.clone())));
    assert_eq!(double.unspan(), &inner);
    // Non-Span passes through unchanged.
    assert_eq!(inner.unspan(), &inner);
    // Mutable variant.
    let mut wrapped_mut = Value::Span(Box::new((pos, Value::Int(99))));
    if let Value::Int(n) = wrapped_mut.unspan_mut() {
        *n = 100;
    }
    assert_eq!(wrapped_mut.unspan(), &Value::Int(100));
}

/// The silent twin of an operator that reports a fault: it answers the same null and writes no
/// line.  `None` for an operator that has none.
pub(crate) fn silent_twin(data: &Data, op: u32) -> Option<u32> {
    let twin = match data.def(op).name() {
        "OpAddInt" => "OpAddIntNullable",
        "OpMinInt" => "OpMinIntNullable",
        "OpMulInt" => "OpMulIntNullable",
        "OpDivInt" => "OpDivIntNullable",
        "OpRemInt" => "OpRemIntNullable",
        "OpGetVector" => "OpGetVectorNullable",
        "OpVectorRef" => "OpVectorRefNullable",
        "OpTextCharacter" => "OpTextCharacterNullable",
        "OpDivFloat" => "OpDivFloatNullable",
        "OpRemFloat" => "OpRemFloatNullable",
        "OpDivSingle" => "OpDivSingleNullable",
        "OpRemSingle" => "OpRemSingleNullable",
        _ => return None,
    };
    let nr = data.def_nr(twin);
    (nr != u32::MAX).then_some(nr)
}

/// Do `a` and `b` name one place, where one of them may read it silently
/// (`Parser::report_reads_once`)?  Source positions do not count.  A shape not named here
/// compares by `==`, and unequal means that nothing is proven of the place: a diagnostic too
/// many, never a null read in silence.
#[must_use]
pub(crate) fn same_read_place(data: &Data, a: &Value, b: &Value) -> bool {
    match (a.unspan(), b.unspan()) {
        (Value::Call(x, xs), Value::Call(y, ys)) => {
            (x == y || silent_twin(data, *x) == Some(*y) || silent_twin(data, *y) == Some(*x))
                && xs.len() == ys.len()
                && xs.iter().zip(ys).all(|(p, q)| same_read_place(data, p, q))
        }
        // The read of a tagged slot, its tag's read and its payload's.
        (Value::If(test, then, els), Value::If(test_b, then_b, els_b)) => {
            same_read_place(data, test, test_b)
                && same_read_place(data, then, then_b)
                && same_read_place(data, els, els_b)
        }
        (x, y) => x == y,
    }
}

/// The present arm of a tagged nullable slot's read — `Parser::nullable_pick`'s
/// `if tag(slot) != 0 { slot.payload } else { OpNullRefSentinel() }` — or `None` for any
/// other `if`.
///
/// Recognised by what the builder BUILDS: the absent arm is the sentinel, the present arm a
/// field read of a slot, and the condition the discriminant test of that SAME slot.  A
/// user's `if` with a sentinel arm is not a projection (see `use_analysis::variant_check_subject`).
pub(crate) fn tag_read_payload<'a>(
    data: &Data,
    cond: &Value,
    then_arm: &'a Value,
    else_arm: &Value,
) -> Option<&'a Value> {
    fn call<'v>(data: &Data, v: &'v Value, op: &str) -> Option<&'v [Value]> {
        match v.unspan() {
            Value::Call(d, args) if data.def(*d).name() == op => Some(args),
            _ => None,
        }
    }
    let is_zero = |v: &Value| matches!(v.unspan(), Value::Int(0));
    if !call(data, else_arm, "OpNullRefSentinel").is_some_and(<[Value]>::is_empty) {
        return None;
    }
    // A payload with a home of its own (`@FR-H-Removed`) is read through its child record.
    let field = call(data, then_arm, "OpRefFromChildRec")
        .and_then(<[Value]>::first)
        .unwrap_or(then_arm);
    let slot = call(data, field, "OpGetField")?.first()?;
    let [absent] = call(data, cond, "OpNot")? else {
        return None;
    };
    let [as_int, zero] = call(data, absent, "OpEqInt")? else {
        return None;
    };
    let [disc] = call(data, as_int, "OpConvIntFromEnum")? else {
        return None;
    };
    let [tag_slot, at] = call(data, disc, "OpGetEnum")? else {
        return None;
    };
    // The payload's read of the slot may be the silent one (`@FR-E-Report`).
    (is_zero(zero) && is_zero(at) && same_read_place(data, tag_slot, slot)).then_some(then_arm)
}
