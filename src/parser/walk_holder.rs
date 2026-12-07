// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-R-WalkPlain` — the holder form (@PLN241 P1c): a walk whose vector sits inside another
//! that grows while it runs re-reads its vector from a root that does not move, at every use,
//! instead of following the holder's moves through the walk table.
//!
//! A walk over `vv[0]` reads the vector through a view, `_vector_1 = vv[0]`, taken once before
//! the loop.  When `vv` grows past its allocation every element of it moves, so the view names
//! storage `vv` no longer uses.  The walk table follows such a move (`walks::rekey` moves the
//! slot's holder); this form needs no table: inside the loop, each view whose place lies
//! strictly below a grown holder is replaced by the expression that defined it, down to a
//! variable that does not move.  A vector slice walk already reads its vector this way
//! (`OpGetVectorNullable(OpGetField(OpGetVector(vv, …)), …)` at every step).
//!
//! Only growth is followed so: an element move of the holder (an insert or a removal before
//! the walked vector, or of it) changes WHICH element the expression names, and registers the
//! walk as a move (`walk_decline_reason`), as does a move of the walked vector itself.

use super::closures::replace_var;
use super::walk_position::resolve_full_place;
use super::walk_replace::ReplacePlace;
use super::{Parser, Value};
use crate::fxhash::FxHashMap as HashMap;

/// A chain longer than this is left to the table: no place the census has seen comes close.
const MAX_DEPTH: u8 = 16;

/// What [`Parser::reread_holder_views`] reads off the function besides the loop.
pub(super) struct HolderScope<'a> {
    /// The function's code before the walk rewrite: where each view variable is defined.
    pub code: &'a Value,
    pub links: &'a HashMap<u16, ReplacePlace>,
    pub aliases: &'a HashMap<u16, ReplacePlace>,
    /// The holders the loop grows (`is_strict_holder_prefix` of the walk's source).
    pub grown: &'a [ReplacePlace],
}

impl Parser {
    /// Rewrite `loop_node` so every view in `vec_expr` that a grown holder moves is read again
    /// from its stable root at each use.  Answers `false`, leaving the loop untouched for the
    /// table, when any view cannot be re-read so.
    ///
    /// The fallback is right because `false` keeps the table, which follows every holder move;
    /// this form only replaces it where the re-read names the same vector the view named.
    pub(super) fn reread_holder_views(
        &self,
        loop_node: &mut Value,
        vec_expr: &Value,
        scope: &HolderScope<'_>,
    ) -> bool {
        if crate::env_once!(std::env::var("LOFT_NO_WALK_HOLDER").is_ok_and(|v| v != "0")) {
            return false;
        }
        let mut views: Vec<u16> = Vec::new();
        vec_expr.walk(&mut |n| {
            if let Value::Var(v) = n
                && !views.contains(v)
            {
                views.push(*v);
            }
        });
        views.retain(|v| self.view_moves(*v, scope));
        if views.is_empty() {
            return false;
        }
        let mut subs = Vec::with_capacity(views.len());
        for v in views {
            let Some(e) = self.stable_view(&Value::Var(v), loop_node, scope, 0) else {
                return false;
            };
            subs.push((v, e));
        }
        for (v, e) in subs {
            replace_var(loop_node, v, &e);
        }
        true
    }

    /// Is `v` a view whose place lies strictly below a holder the loop grows, so that the
    /// growth moves the storage it names?
    fn view_moves(&self, v: u16, scope: &HolderScope<'_>) -> bool {
        let raw = ReplacePlace {
            root: v,
            steps: Vec::new(),
        };
        let p = resolve_full_place(&raw, scope.links, scope.aliases);
        scope
            .grown
            .iter()
            .any(|g| g.steps.len() < p.steps.len() && g.replaces(&p, &self.database))
    }

    /// `e` written as a chain of field and element reads from variables that hold the same
    /// value at every use inside `loop_node` as when the view was taken.
    ///
    /// A moving view is replaced by its one definition.  Any other variable is kept as it is,
    /// and must be assigned at most once in the function and never inside the loop (an
    /// argument: never): then the expression reads it as the view's definition did.  A view
    /// is a compiler temporary (`_vector_N`) or a `match` capture, each defined right where it
    /// is used; a user local bound to `vv[0]` is a copy, not a view.  Any other shape — a
    /// `&` link, a call, an operator, a variable written twice — answers `None`, and the walk
    /// stays on the table, which follows the vector whatever names it.
    fn stable_view(
        &self,
        e: &Value,
        loop_node: &Value,
        scope: &HolderScope<'_>,
        depth: u8,
    ) -> Option<Value> {
        if depth > MAX_DEPTH {
            return None;
        }
        match e.unspan() {
            Value::Int(_) => Some(e.clone()),
            Value::Var(v) => {
                if scope.links.contains_key(v) || assigns(loop_node, *v) {
                    return None;
                }
                let defs = definitions(scope.code, *v);
                if self.view_moves(*v, scope) {
                    let [def] = defs.as_slice() else {
                        return None;
                    };
                    self.stable_view(def, loop_node, scope, depth + 1)
                } else if defs.len() > usize::from(!self.vars.is_argument(*v)) {
                    None
                } else {
                    Some(Value::Var(*v))
                }
            }
            Value::Call(d, args) if !args.is_empty() => {
                let name = self.data.def(*d).name();
                if !matches!(name, "OpGetField" | "OpGetVector" | "OpGetVectorNullable") {
                    return None;
                }
                let mut out = Vec::with_capacity(args.len());
                out.push(self.stable_view(&args[0], loop_node, scope, depth + 1)?);
                for a in &args[1..] {
                    match a.unspan() {
                        Value::Int(_) => out.push(a.clone()),
                        Value::Var(_) => {
                            out.push(self.stable_view(a, loop_node, scope, depth + 1)?)
                        }
                        // `x!` as an index: the null check passed when the view was taken, and
                        // `x` is the value it checked, so the re-read reads `x` alone.
                        Value::Block(bl)
                            if bl.name == "ncr"
                                && matches!(
                                    bl.operators.last().map(Value::unspan),
                                    Some(Value::Var(_))
                                ) =>
                        {
                            let last = bl.operators.last()?;
                            out.push(self.stable_view(last, loop_node, scope, depth + 1)?);
                        }
                        _ => return None,
                    }
                }
                Some(Value::Call(*d, out))
            }
            _ => None,
        }
    }
}

/// Every non-null value `code` assigns to `v`, each statement once: a statement inside a loop
/// counts once, as the view it defines is taken again before each use.
fn definitions(code: &Value, v: u16) -> Vec<Value> {
    let mut out = Vec::new();
    code.walk(&mut |n| {
        if let Value::Set(x, rhs) = n
            && *x == v
            && !matches!(rhs.unspan(), Value::Null)
        {
            out.push(rhs.unspan().clone());
        }
    });
    out
}

/// Does `node` assign `v` anywhere?
fn assigns(node: &Value, v: u16) -> bool {
    node.any_node(&mut |n| matches!(n, Value::Set(x, _) | Value::TuplePut(x, _, _) if *x == v))
}
