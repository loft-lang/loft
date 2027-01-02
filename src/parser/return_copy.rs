// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! When a returned value must be a copy: what a returned local views, whether the source may be
//! absent, and the copy that takes its place.

use super::control::forwards_foreign_store;
use super::{DefType, Parser, Type, Value};
use crate::data::Deps;

impl Parser {
    /// Walk a return expression to find work-ref variables passed as hidden
    /// Reference arguments to struct-returning calls.  Used by `block_result`
    /// to recover deps that `filter_hidden` stripped from the return type.
    /// Issue #120: without this, the work-ref stays a local and gets freed
    /// before the caller reads the return value.
    /// True iff the callee returns a FOREIGN store it never writes into the
    /// hidden return buffer it was handed — `fn f() -> vector { g() }` where
    /// `g`'s result is delivered by `g` itself (a native builtin, or another
    /// forwarder), not built into `f`'s buffer.  Read off the callee's BODY
    /// (the tail is a `Call` whose own callee exposes no hidden heap buffer
    /// arg for `f`'s value), which is pass-stable.  A callee whose body is
    /// not parsed yet (forward ref, `code == Null`) is assumed to CONSUME —
    /// the common multi-site wrapper case #355 needs.
    pub(super) fn callee_forwards_foreign_store(&self, d_nr: u32) -> bool {
        forwards_foreign_store(&self.data, d_nr)
    }

    pub(crate) fn collect_hidden_ref_args(val: &Value, data: &crate::data::Data) -> Vec<u16> {
        match val {
            Value::Call(d_nr, args) => {
                let mut result = Vec::new();
                let attrs = data.def(*d_nr).attributes();
                for (i, attr) in attrs.iter().enumerate() {
                    if attr.hidden
                        && matches!(
                            attr.typedef,
                            Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                        )
                        && let Some(Value::Var(v)) = args.get(i)
                    {
                        result.push(*v);
                    }
                }
                result
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last() {
                    Self::collect_hidden_ref_args(last, data)
                } else {
                    vec![]
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last() {
                    Self::collect_hidden_ref_args(last, data)
                } else {
                    vec![]
                }
            }
            Value::Set(_, inner) => Self::collect_hidden_ref_args(inner, data),
            // P198 convention: the parser wraps most expressions — including a
            // body-tail call — in `Value::Span` for diagnostics.  Unwrap so a
            // `Span(Call(...))` tail is recognised, matching the Block/Insert/
            // Set/If arms.  Without this, a thin wrapper `fn f() -> S { g() }`
            // whose tail is `Span(Call(g, [..., __ref_N]))` recovers no hidden
            // work-ref, `ref_return` never promotes the placeholder to f's
            // hidden return dest, and the local `__ref_N` is freed at f's exit
            // — corrupting the returned struct's store once it is reused (#299).
            Value::Span(b) => Self::collect_hidden_ref_args(&b.1, data),
            Value::If(_, t, f) => {
                let mut r = Self::collect_hidden_ref_args(t, data);
                r.extend(Self::collect_hidden_ref_args(f, data));
                r
            }
            _ => vec![],
        }
    }

    /// #306: true when a ref-typed return value may alias a LOCAL's store —
    /// a transitive dep of `ls` resolves to a variable that is not a function
    /// attribute.  The direct `ls` entries themselves are the NRVO-promotion
    /// candidates (handled by `ref_return`); it is their *deps* that reveal a
    /// borrow.  Such a view dangles the moment the local owner's store is
    /// freed at function exit, so the return value must be materialised.
    /// @PLN85 move-on-block-return — does block body `l` DEFINE variable `v`
    /// (an assignment `Set(v, …)` at statement level, incl. through Span/Line/
    /// Insert wrappers)? True ⇒ `v` is a fresh block-local that dies at block
    /// exit, so a tail viewing it must be materialised (copied) rather than
    /// escaping as a borrow. False ⇒ `v` is defined in an enclosing scope (an
    /// outer local / param returned by the block) — a genuine borrow to keep.
    /// Is `v` BOUND to a branch join (`v = if c { … } else { … }`)?  Ask before renaming a
    /// local onto the caller's return buffer: a local this answers `true` for may not be.
    ///
    /// Enforces @FR-O-Owner / @FR-O-Move.  The rename is sound only where the local's value
    /// is BUILT INTO the buffer, as a literal is.  A join is not: each arm mints its own
    /// backing and the assignment REBINDS the slot (`PutRef`), so the buffer ends up with
    /// no owner and the arm's store is handed back to a caller whose binding does not name
    /// it — two stores with no owner, from one return.  Refusing the rename leaves the
    /// candidate on `Bind`, which keeps the local and copies it into a separate `__retbuf`;
    /// that is the delivery a join written at the function TAIL already takes.
    ///
    /// The question is STRUCTURAL rather than a reading of `deps` because the answer is
    /// needed on pass 1, where the deps are still empty (`vector_db` runs only on pass 2).
    /// The two passes must agree here — the verdict decides whether the function takes a
    /// hidden buffer argument, so a verdict that differed would move the ABI between them.
    /// `match` lowers to nested `If`, so one shape covers both spellings.
    ///
    /// Asked of the WHOLE body, a loop's and a branch's statements included, as the sibling
    /// questions below are: `for … { v = if c { f(v) } else { v } }` is the same rebind one
    /// level in, and a local renamed there is handed to `f` as the argument AND as the buffer
    /// `f` empties first (@FR-O-Buffer) — the function answered `[]` (loft#2988).
    /// Is the vector local `v` rebound, inside a LOOP or a BRANCH, from a call handed a return
    /// buffer of its own (`v = f(…, __ref_N)`)?  Such a rebind points `v` at that buffer's store
    /// instead of filling `v`'s, and the collapse that hands the call `v` itself fires only for
    /// a rebind on the straight line.  So a local renamed onto the return buffer would answer a
    /// store its caller never handed in, and the caller, freeing only its own buffer, leaks it
    /// (loft#1599).  A literal, a copy and `[]` refill the buffer in place and are not asked.
    pub(super) fn var_call_rebound_nested(&self, l: &[Value], v: u16) -> bool {
        fn own_buffer(a: &Value, this: &Parser) -> bool {
            let Value::Var(b) = a.unspan() else {
                return false;
            };
            let vector = matches!(this.vars.tp(*b).base(), Type::Vector(_, _));
            vector && this.vars.label(*b).starts_with("__ref_")
        }
        fn walk(op: &Value, v: u16, nested: bool, this: &Parser) -> bool {
            match op.unspan() {
                Value::Set(w, rhs) if *w == v && nested => {
                    let Value::Call(_, args) = rhs.unspan() else {
                        return false;
                    };
                    args.iter().any(|a| own_buffer(a, this))
                }
                Value::Loop(bl) => bl.operators.iter().any(|o| walk(o, v, true, this)),
                Value::If(_, t, f) => walk(t, v, true, this) || walk(f, v, true, this),
                Value::Block(bl) => bl.operators.iter().any(|o| walk(o, v, nested, this)),
                Value::Insert(ops) => ops.iter().any(|o| walk(o, v, nested, this)),
                _ => false,
            }
        }
        l.iter().any(|op| walk(op, v, false, self))
    }

    /// Is the vector local `v` rebound, ANYWHERE in the body, from a call that READS `v`
    /// through one of its arguments (`v = g(v)`, `v = f(w, v.len())`)?  Once `v` is renamed
    /// onto the return buffer, the straight-line collapse hands that call `v` itself as ITS
    /// return buffer, so the callee empties the buffer it is reading — `acc = g(acc)` answered
    /// `[]` on both backends (loft#1895).  Refusing the rename leaves `v` a local of its own
    /// on `Bind`: the call fills a work-ref and the return copies `v` into the buffer.
    ///
    /// Structural, so both passes agree: it asks for the call and the mention, never for the
    /// `__ref_N` the call is handed, which a callee declared later has on pass 2 only.
    pub(super) fn var_rebound_reading_itself(&self, l: &[Value], v: u16) -> bool {
        fn reads(arg: &Value, v: u16) -> bool {
            let mut seen = false;
            arg.walk(&mut |n| {
                if matches!(n, Value::Var(x) if *x == v) {
                    seen = true;
                }
            });
            seen
        }
        fn walk(op: &Value, v: u16, this: &Parser) -> bool {
            match op.unspan() {
                Value::Set(w, rhs) if *w == v => {
                    let Value::Call(d, args) = rhs.unspan() else {
                        return false;
                    };
                    !this.data.def(*d).name.starts_with("Op") && args.iter().any(|a| reads(a, v))
                }
                Value::Loop(bl) | Value::Block(bl) => bl.operators.iter().any(|o| walk(o, v, this)),
                Value::If(_, t, f) => walk(t, v, this) || walk(f, v, this),
                Value::Insert(ops) => ops.iter().any(|o| walk(o, v, this)),
                _ => false,
            }
        }
        l.iter().any(|op| walk(op, v, self))
    }

    /// Is the vector local `v` bound, ANYWHERE in the body, from a call that cannot be handed a
    /// buffer at all — one returning a vector with no `__ref_N` among its arguments, which is a
    /// native (`arguments()`, `s.split(',')`, `j.keys()`) handing back a FRESH store?  The
    /// collapse that makes a straight-line rebind fill the buffer hands the call `v` itself as
    /// its buffer; such a call has no buffer to hand, so the bind points `v` at the fresh store
    /// and a local renamed onto the return buffer answers a store its caller never handed in —
    /// loft#1599's leak, reached on the straight line.  Measured: `fn r() -> vector<text> { p =
    /// arguments(); p }` leaked one store per call on both backends (the interpreter hid it
    /// while the callee's unguarded free of the caller's buffer let the fresh store reuse that
    /// number, and leaked as soon as the right-hand side allocated first).
    ///
    /// The verdict must be the same on both passes, and is: a stdlib native is complete on
    /// both, and a loft function returning a vector is handed a buffer on every pass it is
    /// known on (the buffer is reserved at signature time); one declared later has no known
    /// return type on pass 1 and a buffer on pass 2, so neither pass asks about it.
    pub(super) fn var_bound_from_fresh_call(&self, l: &[Value], v: u16) -> bool {
        fn fresh_call(rhs: &Value, this: &Parser) -> bool {
            match rhs.unspan() {
                // A file read (`f#read(n) as vector<T>`) fills a temp of its own and answers it:
                // renamed onto the buffer, the bind re-pointed the caller's handle at that store,
                // which no one released — one leak per call (loft#2760).
                Value::Block(bl) => matches!(
                    bl.name,
                    "Vector comprehension"
                        | "reduce"
                        | "iter_vec"
                        | "predicted_vec_call"
                        | "reading file"
                ),
                Value::CallRef(_, _) => true,
                Value::Call(d, args) => {
                    let def = this.data.def(*d);
                    !def.name.starts_with("Op")
                        && matches!(def.returned().base(), Type::Vector(_, _))
                        // A function that forwards such a call is handed a buffer and leaves it
                        // alone: its answer is the store of the call it forwards (loft#3360).
                        && (this.callee_forwards_foreign_store(*d)
                            || !args.iter().any(|a| {
                                matches!(a.unspan(), Value::Var(b)
                                    if this.vars.label(*b).starts_with("__ref_"))
                            }))
                }
                _ => false,
            }
        }
        fn walk(op: &Value, v: u16, this: &Parser) -> bool {
            match op.unspan() {
                Value::Set(w, rhs) if *w == v => fresh_call(rhs, this),
                Value::Loop(bl) | Value::Block(bl) => bl.operators.iter().any(|o| walk(o, v, this)),
                Value::If(_, t, f) => walk(t, v, this) || walk(f, v, this),
                Value::Insert(ops) => ops.iter().any(|o| walk(o, v, this)),
                _ => false,
            }
        }
        l.iter().any(|op| walk(op, v, self))
    }

    pub(super) fn var_bound_to_branch(l: &[Value], v: u16) -> bool {
        fn rhs_is_branch(node: &Value) -> bool {
            match node.unspan() {
                Value::If(_, _, _) => true,
                Value::Block(bl) => bl.operators.last().is_some_and(rhs_is_branch),
                Value::Insert(ops) => ops.last().is_some_and(rhs_is_branch),
                _ => false,
            }
        }
        fn scan(op: &Value, v: u16) -> bool {
            match op.unspan() {
                Value::Set(w, rhs) => *w == v && rhs_is_branch(rhs),
                Value::Insert(ops) => ops.iter().any(|o| scan(o, v)),
                Value::Block(bl) | Value::Loop(bl) => bl.operators.iter().any(|o| scan(o, v)),
                Value::If(_, t, f) => scan(t, v) || scan(f, v),
                _ => false,
            }
        }
        l.iter().any(|op| scan(op, v))
    }

    /// A branch in STATEMENT position yields nothing, so every arm of it discards — in the
    /// BODY and in the TYPE alike, because the interpreter balances its eval stack against
    /// both.
    ///
    /// An arm that already dropped its tail keeps only the wrong type; an arm that still ends
    /// in its value keeps only the wrong body.  Both were measured, and each leaves the stack
    /// off by one in its own direction: `else { 5 }` (dropped body, `integer` type) promised a
    /// value it never pushed, and the value-carrying middle arm of an `else if` CHAIN pushed
    /// one nothing pops.  So the arm is made to discard both ways, which is what a statement
    /// means and what the `;` form has always done.
    ///
    /// A DIVERGING arm is left alone: `Never` is not a claim to yield, and control leaves
    /// before the branch's end.
    ///
    /// Recurses through an `else if` chain, whose arms are nested `If` values rather than
    /// blocks, so a value-carrying middle arm is reached too.
    pub(super) fn void_dropped_statement_arms(v: &mut Value) {
        match v {
            Value::Span(b) => Self::void_dropped_statement_arms(&mut b.1),
            // Only the ARMS of a branch, and only reached THROUGH the branch.  A bare `Block`
            // in statement position must never be touched: a keyed literal through a CAPTURE
            // arrives as exactly that — a block whose ops build STRAIGHT INTO the destination
            // (@PLN93 build-into-target, loft#1326) — so dropping its tail and voiding its type
            // destroys the build and the collection reads as `0xDEADBEEF` under `LOFT_POISON=1`.
            // The defect this cures is a BRANCH's arms disagreeing with themselves, and nothing
            // wider.
            Value::If(_, t, f) => {
                Self::void_statement_arm(t);
                Self::void_statement_arm(f);
            }
            _ => {}
        }
    }

    /// One arm of a branch already known to be in STATEMENT position: make it discard in the
    /// BODY and in the TYPE alike.
    ///
    /// Recurses through an `else if` chain, whose arms are nested `If` values rather than
    /// blocks, so a value-carrying middle arm is reached too.
    fn void_statement_arm(v: &mut Value) {
        match v {
            Value::Span(b) => Self::void_statement_arm(&mut b.1),
            Value::If(_, t, f) => {
                Self::void_statement_arm(t);
                Self::void_statement_arm(f);
            }
            Value::Block(bl) => {
                if matches!(bl.result.base(), Type::Void | Type::Never) {
                    return;
                }
                if let Some(tail) = bl.operators.last_mut()
                    && !matches!(tail.unspan(), Value::Drop(_))
                {
                    let value = std::mem::replace(tail, Value::Null);
                    *tail = Value::Drop(Box::new(value));
                }
                bl.result = Type::Void;
            }
            _ => {}
        }
    }

    pub(super) fn block_defines_var(l: &[Value], v: u16) -> bool {
        l.iter().any(|op| Self::stmt_defines_var(op, v))
    }

    /// loft#918 — the variable a block hands back, when its tail is nothing but a
    /// name: `… ; w_t }` and `… ; return w_t; }` both answer `w_t`.
    ///
    /// Both spellings reach the same promotion, so both must be recognised — the
    /// explicit `return` form types as `Never` rather than as the variable, which is
    /// why the caller cannot read the tail's TYPE to find it.
    pub(super) fn tail_bare_var(l: &[Value]) -> Option<u16> {
        let mut node = l.last()?;
        loop {
            match node.unspan() {
                Value::Var(v) => return Some(*v),
                Value::Return(inner) => node = inner,
                _ => return None,
            }
        }
    }

    fn stmt_defines_var(op: &Value, v: u16) -> bool {
        match op.unspan() {
            Value::Set(w, _) => *w == v,
            Value::Insert(ops) => ops.iter().any(|o| Self::stmt_defines_var(o, v)),
            _ => false,
        }
    }

    pub(super) fn return_views_local(&self, ls: &[u16]) -> bool {
        let attr_names = &self.data.def(self.context).attr_names;
        // A SELF-dep on a user local is the mark a self-read rebind leaves (`cur = cur.next`,
        // #328): the local views a record reached through its own field, which may be any
        // store this frame frees — a sibling local's, as in a walker over a chain built
        // here.  The walk below cannot see it, because the local is already in `seen`, so
        // it read as an owner and the view was handed up raw (loft#1337, @FR-F-Ret).  A
        // mint's self-dep (a work-ref) is the ownership marker, not a view.
        if ls.iter().any(|&v| {
            v < self.vars.count()
                && !attr_names.contains_key(self.vars.name(v))
                && !self.var_is_mint(v)
                && self.vars.tp(v).depend().contains(&v)
        }) {
            return true;
        }
        let mut work: Vec<u16> = ls.to_vec();
        let mut seen: std::collections::HashSet<u16> = work.iter().copied().collect();
        let mut i = 0;
        while i < work.len() {
            let v = work[i];
            i += 1;
            if v >= self.vars.count() {
                continue;
            }
            for d in self.vars.tp(v).depend() {
                if d < self.vars.count() && seen.insert(d) {
                    // `@FR-H-Move` — a `??` temp whose join borrows nothing holds the store
                    // its local owns on that path, and every other arm's store is a mint
                    // of this frame: the local is no view, so its return moves.  Read as a
                    // view, the return copied it, a second structure whose drop hook ran
                    // again (loft#2737).  The mark holds only for a local's FIRST binding
                    // (`Parser::parse_assign` clears it on a rebind).
                    // `LOFT_NO_OWNED_JOIN_RETURN=1` copies again.
                    if self.vars.is_owned_join(d)
                        && !crate::env_once!(
                            std::env::var_os("LOFT_NO_OWNED_JOIN_RETURN").is_some()
                        )
                    {
                        continue;
                    }
                    if !attr_names.contains_key(self.vars.name(d)) {
                        return true; // borrows from a non-parameter local
                    }
                    work.push(d);
                }
            }
        }
        false
    }

    /// Is `d` a MINT — a compiler-generated slot that OWNS the store it points at,
    /// minted to back one binding (`__vdb_N`, a return work-ref)?
    ///
    /// The middle of @FR-O-Proxy's three readings, and the one that makes the other two
    /// separable: a dep on a mint says *I own a store*, a dep on anything else that is
    /// not a parameter says *I borrow that one*.  Both facts are read, because neither
    /// alone answers it — `_elm_N` and `__lift_N` are compiler-generated too and are
    /// borrows (`inline_ref`, so they own nothing), while a user local that owns a store
    /// is still somebody else's owner as far as this binding is concerned.
    fn var_is_mint(&self, d: u16) -> bool {
        self.vars.is_compiler_generated(d) && self.vars.owns_store(d)
    }

    /// Is `d` a vector's OWN backing — a compiler-generated record of a `main_vector<T>`
    /// wrapper, whose one field is the vector (`__vdb_N`)?  A projection rooted there is the
    /// vector itself, not a view into another value; the mint @FR-O-Proxy means.
    fn var_is_vector_backing(&self, d: u16) -> bool {
        self.vars.is_compiler_generated(d)
            && matches!(self.vars.tp(d).base(), Type::Reference(t, _)
                if self.data.def(*t).name().starts_with("main_vector<"))
    }

    /// Does expression `e` READ OUT OF a store this function frees — an element or field
    /// of a local, or of an inline call's temporary?
    ///
    /// The same shape `return_projects_into_local` recognises at a tail, with one
    /// difference that matters at a BINDING: a projection rooted at a MINT is not a
    /// borrow.  The vector backing rewrites an owned literal into `OpGetField(__vdb_N, 0)`
    /// on pass 2, so reading the tail predicate here verbatim called `vv = [[…]]` a view
    /// of something on pass 2 and not on pass 1 — a verdict that moves between the
    /// passes, which at this site moves the ABI with it.  @FR-O-Proxy via
    /// [`var_is_mint`](Self::var_is_mint) is what keeps the two passes saying the same
    /// thing.
    fn expr_borrows_local(&self, e: &Value) -> bool {
        let (get_field, get_vector) = (
            self.data.def_nr("OpGetField"),
            self.data.def_nr("OpGetVector"),
        );
        match e.unspan() {
            Value::Call(d, args) if *d == get_field || *d == get_vector => {
                match args.first().map(Self::projection_base) {
                    // Only the binding's OWN backing is exempt: a vector wrapper mint
                    // (`__vdb_N`), whose one field IS the vector.  A projection into any
                    // other local — a match subject, a work-ref — reads a PART of a store
                    // the function frees: a borrow (loft#2314).  Decided on the base's type,
                    // which both passes agree on.
                    Some(Value::Var(base)) => {
                        !self.vars.is_argument(*base) && !self.var_is_vector_backing(*base)
                    }
                    Some(inner @ Value::Call(bd, _)) if *bd == get_field || *bd == get_vector => {
                        self.expr_borrows_local(inner)
                    }
                    // An inline call's result is an owned temporary (`__lift_N`), freed
                    // on the way out — the H9 case.
                    Some(Value::Call(_, _)) => true,
                    // …and so is what a choice answers on such an arm.
                    Some(choice @ Value::If(..)) => self.choice_in_frame(choice),
                    _ => false,
                }
            }
            Value::Block(bl) if Self::is_written_block(bl) => bl
                .operators
                .last()
                .is_some_and(|last| self.expr_borrows_local(last)),
            _ => false,
        }
    }

    /// Is `v` DEFINED by a projection into something this function frees?  The same
    /// question `return_projects_into_local` asks of a tail, asked of the statement that
    /// produced the tail's variable.
    ///
    /// It exists because one projection shape cannot answer through `deps`.  A read out
    /// of an inline call's result (`e = mk().items; e`) borrows a `__lift_N` temp, and
    /// loft#882/#889 record the container dep at the SUBSCRIPT only — a bare field read
    /// is left to "the delivery machinery already copies out", which is true of the tail
    /// `mk().items` and false the moment the read is BOUND: the tail is then a bare
    /// `Var` with an empty dep list, so the rename fires, `e` becomes `__retbuf`, and
    /// `OpFreeRef(__lift_1)` two statements later frees what it now points at.
    /// @FR-O-Borrow — the borrow is real whether or not a dep records it.
    /// Does a `return v` among `stmts` hand back a vector local DEFINED as a view into
    /// something this frame frees ([`Self::var_defined_by_projection`] over the whole
    /// `body`) — a field of an inline call's lifted record above all, whose deps name the
    /// call's arguments rather than the temporary (loft#2443)?
    pub(super) fn mid_return_views_frame_temp(&self, stmts: &[Value], body: &[Value]) -> bool {
        fn walk(p: &Parser, v: &Value, body: &[Value]) -> bool {
            match v.unspan() {
                Value::Return(inner) => match inner.unspan() {
                    Value::Var(r) => {
                        p.vars.exists(*r)
                            && !p.vars.is_argument(*r)
                            && matches!(p.vars.tp(*r).base(), Type::Vector(_, _))
                            && p.var_defined_by_projection(body, *r)
                    }
                    _ => false,
                },
                Value::If(_, t, f) => walk(p, t, body) || walk(p, f, body),
                Value::Block(bl) => bl.operators.iter().any(|x| walk(p, x, body)),
                Value::Insert(ops) => ops.iter().any(|x| walk(p, x, body)),
                Value::Loop(bl) => bl.operators.iter().any(|x| walk(p, x, body)),
                _ => false,
            }
        }
        stmts.iter().any(|s| walk(self, s, body))
    }

    /// `@FR-F-Ret`, `@FR-O-Borrow` — is the record local `v` bound, in an arm or whole, to a part of
    /// a value this frame builds and never names: an element of a list literal
    /// (`ft = [mk(5)][0]!`), or a member two deep in a call's answer (`ft = ey(k).e.tp`)?  No dep
    /// names that value on the first pass, so the local reads as the owner of a store and would be
    /// renamed onto the caller's buffer.  `LOFT_NO_UNNAMED_PART_COPY=1` answers no.
    pub(super) fn var_bound_to_unnamed_part(&self, body: &[Value], v: u16) -> bool {
        if crate::env_once!(std::env::var_os("LOFT_NO_UNNAMED_PART_COPY").is_some()) {
            return false;
        }
        let mut found = false;
        for s in body {
            s.walk(&mut |n| {
                if let Value::Set(w, rhs) = n
                    && *w == v
                {
                    found = found || self.reads_an_unnamed_part(rhs, &[]);
                }
            });
        }
        found
    }

    /// Does `value`, or an arm of it, read a part of a value built where it stands?  `before` are
    /// the statements ahead of it, which bind the temporaries it reads.
    fn reads_an_unnamed_part(&self, value: &Value, before: &[Value]) -> bool {
        match value.unspan() {
            Value::If(_, t, f) => {
                self.reads_an_unnamed_part(t, before) || self.reads_an_unnamed_part(f, before)
            }
            Value::Block(bl) => bl
                .operators
                .split_last()
                .is_some_and(|(last, ahead)| self.reads_an_unnamed_part(last, ahead)),
            Value::Insert(ops) => ops
                .split_last()
                .is_some_and(|(last, ahead)| self.reads_an_unnamed_part(last, ahead)),
            // The element a discharge holds (`_ncr_1`).
            Value::Var(held) if self.vars.is_compiler_generated(*held) => before.iter().any(|op| {
                matches!(op.unspan(), Value::Set(w, read) if w == held
                    && self.reads_an_unnamed_part(read, &[]))
            }),
            Value::Call(d, args) if crate::use_analysis::names_a_place(&self.data, *d) => {
                args.first().is_some_and(|base| match base.unspan() {
                    Value::Block(bl) => {
                        !matches!(bl.name, "ncr" | "ncc" | "inline ref")
                            || self.reads_an_unnamed_part(base, &[])
                    }
                    // A member of a member of a call's answer: the inner part is copied out.
                    Value::Call(inner, below)
                        if crate::use_analysis::names_a_place(&self.data, *inner)
                            && matches!(below.first().map(Value::unspan), Some(Value::Call(f, _))
                                if self.data.loft_defined(*f)) =>
                    {
                        true
                    }
                    _ => self.reads_an_unnamed_part(base, &[]),
                })
            }
            _ => false,
        }
    }

    pub(super) fn var_defined_by_projection(&self, body: &[Value], v: u16) -> bool {
        // Every assignment counts, an arm's too: a `match` binds its arm's capture inside the
        // `If` that tests the arm, and any one of them borrowing makes the value a view on
        // that path (loft#2314).
        fn any_def(node: &Value, v: u16, f: &mut dyn FnMut(&Value) -> bool) -> bool {
            match node.unspan() {
                Value::Set(w, rhs) if *w == v => f(rhs),
                Value::Insert(ops) => ops.iter().any(|o| any_def(o, v, f)),
                Value::Block(bl) => bl.operators.iter().any(|o| any_def(o, v, f)),
                Value::If(_, t, e) => any_def(t, v, f) || any_def(e, v, f),
                Value::Set(_, rhs) => any_def(rhs, v, f),
                _ => false,
            }
        }
        body.iter()
            .any(|s| any_def(s, v, &mut |rhs| self.expr_borrows_local(rhs)))
    }

    /// Does `v` BORROW another local's store?  The BINDING form of the view a tail
    /// spells inline — `e = vv[0]; e` beside the bare `vv[0]`, `e = t.0; e` beside `t.0`.
    ///
    /// Ask before renaming a local onto the caller's return buffer.  The rename says
    /// *this local IS the buffer*, which is an ownership claim; for a view the owner is
    /// the base local, the callee frees it at scope exit, and the caller is handed a
    /// store that has been freed and recycled.  Enforces @FR-O-Move / @FR-O-Borrow: a
    /// value that aliases another must not be transferred out as owned — the caller
    /// COPIES instead, which is what refusing the rename leaves, on `Bind`.
    ///
    /// @FR-O-Oracle is the fact this wants, and it is structurally unavailable at a
    /// PARSER site: the oracle classifies a finished body from `data.def(d_nr).code`
    /// and the parser has no def handle.  So it reads the sharpened @FR-O-Proxy fact the same
    /// register writes down — a dep list carries THREE meanings, not two: EMPTY (no
    /// store yet), a dep on the binding's OWN mint (`__vdb_N`, which says *I own a
    /// store*), and a dep on ANOTHER LOCAL (*I borrow that one*).  Only the third is a
    /// borrow, so bare non-emptiness is the wrong reading.
    ///
    /// Skipping the mint is what makes the verdict agree on BOTH PARSER PASSES, and
    /// that is a correctness requirement rather than a refinement.  `vector_db` adds
    /// the mint dep on pass 2 only, while a borrow dep comes from the projection and
    /// is present on both: an owning `o` reads `[]` then `["__vdb_1"]`, a viewing `e`
    /// reads `["vv"]` on both.  Bare non-emptiness would therefore answer *owns* on
    /// pass 1 and *borrows* on pass 2 for one body — and this verdict decides whether
    /// the function takes a hidden buffer argument, so the ABI would move between the
    /// passes.  `var_bound_to_branch` states the same
    /// two-pass obligation and answers it structurally, for the same reason.
    ///
    /// An ARGUMENT dep is deliberately not a borrow here: the CALLER owns that store,
    /// so it outlives the call, and `classify_vector_delivery`'s `CopyBorrow` leg
    /// already gives that shape value semantics.
    /// `@FR-F-Ret` — does this candidate view a store the ENCLOSING frame holds?
    ///
    /// The CAPTURE twin of [`Self::var_views_local`] and [`Self::var_views_an_argument`]: the
    /// local case DANGLES, the argument case ALIASES the caller, and this one aliases the frame
    /// that built the closure.  `(L-CapHeap)` shares the store in the direction the closure
    /// READS and says nothing about what it RETURNS, so `(F-Ret)` is unopposed.
    ///
    /// TWO SPELLINGS, because the two PASSES represent a capture differently: on pass 1 it is a
    /// NAME (`captured_names`, empty again by pass 2), and by pass 2 it is a read out of the
    /// closure RECORD, so the fact has moved into a dep naming `__closure`.  A matcher keyed on
    /// either alone fires on one pass and not the other.
    fn var_views_a_capture(&self, v: u16, body: &[Value]) -> bool {
        if v >= self.vars.count() {
            return false;
        }
        // A MINT owns its store whatever its fields were READ from — the same reasoning
        // `var_views_local` applies when it walks through one.
        if self.var_is_mint(v) {
            return false;
        }
        let named = |v: u16| {
            v < self.vars.count()
                && self
                    .captured_names
                    .iter()
                    .any(|(name, _)| name == self.vars.name(v))
        };
        let from_closure = |v: u16| {
            v < self.vars.count()
                && self
                    .vars
                    .tp(v)
                    .depend()
                    .iter()
                    .any(|&d| d < self.vars.count() && self.vars.label(d) == "__closure")
        };
        if named(v) || from_closure(v) {
            return true;
        }
        // A LOCAL bound from either spelling.  On pass 1 `e = q` gives `e` no deps at all, so
        // the binding has to be read off the BODY.
        body.iter()
            .any(|op| Self::set_rhs_names(&self.data, op, v, &named))
    }

    /// Is `v` assigned anywhere in this op from a PLACE whose root satisfies `pred`?
    fn set_rhs_names(
        data: &crate::data::Data,
        op: &Value,
        v: u16,
        pred: &dyn Fn(u16) -> bool,
    ) -> bool {
        match op.unspan() {
            Value::Set(w, rhs) => {
                (*w == v && Self::place_root(data, rhs).is_some_and(pred))
                    || Self::set_rhs_names(data, rhs, v, pred)
            }
            Value::Return(inner) | Value::Drop(inner) => Self::set_rhs_names(data, inner, v, pred),
            Value::If(c, t, e) => {
                Self::set_rhs_names(data, c, v, pred)
                    || Self::set_rhs_names(data, t, v, pred)
                    || Self::set_rhs_names(data, e, v, pred)
            }
            Value::Block(bl) | Value::Loop(bl) => bl
                .operators
                .iter()
                .any(|o| Self::set_rhs_names(data, o, v, pred)),
            Value::Insert(ops) | Value::Parallel(ops) => {
                ops.iter().any(|o| Self::set_rhs_names(data, o, v, pred))
            }
            _ => false,
        }
    }

    /// The variable a value is a PLACE of — itself, or the container a projection chain reads
    /// out of.  `None` for anything that is not a place, a CALL above all: walking a general
    /// call's first argument as a projection base reads `f(__closure, …)` as a view of the
    /// capture.
    pub(super) fn place_root(data: &crate::data::Data, val: &Value) -> Option<u16> {
        match val.unspan() {
            Value::Var(u) => Some(*u),
            Value::Return(inner) | Value::Drop(inner) => Self::place_root(data, inner),
            Value::Block(bl) => bl.operators.last().and_then(|t| Self::place_root(data, t)),
            Value::Insert(ops) => ops.last().and_then(|t| Self::place_root(data, t)),
            other => crate::use_analysis::projection_container_var(data, other),
        }
    }

    /// Is this tail, itself, a `DbRef` read out of the closure record?  The pass-2 spelling of a
    /// bare capture tail, and deliberately NOT reached through a block: an object literal's
    /// block also bottoms out in the closure when one of its FIELDS reads a capture, and
    /// materialising that copies a freshly minted record per call.
    fn tail_is_closure_read(&self, tail: Option<&Value>) -> bool {
        let mut node = match tail {
            Some(t) => t.unspan(),
            None => return false,
        };
        loop {
            match node {
                Value::Return(inner) | Value::Drop(inner) => node = inner.unspan(),
                Value::Call(d, args) if self.data.def(*d).name() == "OpGetDbRef" => {
                    // The BASE must be the closure record.  `OpGetDbRef` is also how an
                    // auto-Reference POINTER FIELD is read (`h.link`), so the op alone names
                    // two notions: without this the control in
                    // `1374-an-absent-pointer-leaves-its-slot-as-nullref` materialised an
                    // absent pointer field and stopped answering null, on both backends.
                    return matches!(
                        args.first().map(Value::unspan),
                        Some(Value::Var(v)) if *v < self.vars.count()
                            && self.vars.label(*v) == "__closure"
                    );
                }
                _ => return false,
            }
        }
    }

    /// [`Self::var_views_a_capture`] over a dep LIST, plus the TAIL — a bare capture tail
    /// publishes no dep at all on pass 1, so `ls` is empty and only the tail names it.
    ///
    /// ⚠ Only meaningful at the FUNCTION's return: `block_result` runs for every block, so the
    /// caller asks this under `context == "return from block"`.
    pub(super) fn return_views_a_capture(&self, ls: &[u16], body: &[Value]) -> bool {
        if self.tail_is_closure_read(body.last()) {
            return true;
        }
        // A dep on the closure RECORD itself: an `if` whose arm reads a capture carries
        // `__closure` in the value's own deps, with no local in between to ask.
        if ls
            .iter()
            .any(|&d| d < self.vars.count() && self.vars.label(d) == "__closure")
        {
            return true;
        }
        ls.iter().any(|&v| self.var_views_a_capture(v, body))
            || body
                .last()
                .and_then(|t| Self::place_root(&self.data, t))
                .is_some_and(|v| self.var_views_a_capture(v, body))
    }

    /// loft#1482, `@FR-F-Ret` — does this candidate BORROW a store the CALLER still holds?
    ///
    /// The ARGUMENT twin of [`Self::var_views_local`], and the question that one
    /// deliberately does not ask: it walks PAST an argument dep because the caller's store
    /// outlives the frame, so nothing dangles.  Nothing dangles here either — the value
    /// ALIASES.  Renaming such a local onto `__retbuf` publishes *the result IS the buffer
    /// you allocated* over a record the caller already owns, so a write through one call's
    /// result lands in the argument the next call reads.
    ///
    /// Shallow on purpose, and the depth is the rule rather than a budget: a record bind
    /// COPIES (`(B-Copy)`), so a local one hop further along (`e = p[0]; e2 = e; e2`) owns
    /// its own store and is free to carry the rename.  Only a local whose OWN deps name a
    /// parameter is still looking at the caller's record.
    ///
    /// The one home for the notion — [`Self::return_views_an_argument`] is this predicate
    /// over a dep LIST, and the two must answer alike or a delivery and a promotion would
    /// disagree about the same variable.
    pub(super) fn var_views_an_argument(&self, v: u16) -> bool {
        v < self.vars.count()
            && !self.vars.is_argument(v)
            && self
                .vars
                .tp(v)
                .depend()
                .iter()
                .any(|&d| d < self.vars.count() && self.vars.is_argument(d))
    }

    /// `@FR-R-Rebind` (U4, the bind form) with `@FR-B-Copy` — the by-value record parameter
    /// whose whole copy is local `v`'s one bind, `r = p`, when no statement after that bind reads
    /// `p` and the body has no `return`.  Such a local may BE the return buffer: the bind lowers
    /// as a copy into it ([`Self::copy_param_into_buffer`]), made once per call where it was
    /// made twice (into the local, then into the buffer), and at `x = f(x)`, where the caller
    /// hands `x`'s record as the buffer and as `p`, it is a copy onto itself
    /// (`@FR-H-CopySelf`), so the writes after it land in place.  Nothing reads `p` after the
    /// bind, so no read can see those writes.  `None` answers every other shape: a second
    /// bind, a bind inside a branch or a loop, a source that is not a whole by-value parameter
    /// of `v`'s own type, a later read of the parameter, an early exit.
    /// `LOFT_NO_PARAM_COPY_BUFFER=1` answers `None`.
    pub(super) fn param_copy_bind(&self, v: u16, body: &[Value]) -> Option<u16> {
        // Asked on the first pass, which decides the rename: on the second the renamed local is
        // the buffer argument, and a local the first pass kept is not renamed late.
        if crate::keys::param_copy_buffer_off()
            || !self.first_pass
            || v >= self.vars.count()
            || self.vars.is_argument(v)
        {
            return None;
        }
        let Type::Reference(td, _) = self.vars.tp(v) else {
            return None;
        };
        let td = *td;
        let mut at: Option<(usize, u16)> = None;
        for (i, s) in body.iter().enumerate() {
            match s.unspan() {
                Value::Set(x, val) if *x == v => {
                    let Value::Var(p) = val.unspan() else {
                        return None;
                    };
                    if at.is_some() {
                        return None;
                    }
                    at = Some((i, *p));
                }
                other => {
                    if other.any_node(&mut |n| matches!(n, Value::Set(x, _) if *x == v)) {
                        return None;
                    }
                }
            }
        }
        let (i, p) = at?;
        if p >= self.vars.count() || !self.vars.is_argument(p) || self.is_hidden_param(p) {
            return None;
        }
        if !matches!(self.vars.tp(p), Type::Reference(d, _) if *d == td) {
            return None;
        }
        if body[i + 1..].iter().any(|s| s.reads_var(p))
            || body
                .iter()
                .any(|s| s.any_node(&mut |n| matches!(n, Value::Return(_))))
        {
            return None;
        }
        Some(p)
    }

    pub(super) fn var_views_local(&self, v: u16) -> bool {
        let mut work: Vec<u16> = vec![v];
        let mut seen: std::collections::HashSet<u16> = work.iter().copied().collect();
        let mut i = 0;
        while i < work.len() {
            let cur = work[i];
            i += 1;
            if cur >= self.vars.count() {
                continue;
            }
            for d in self.vars.tp(cur).depend() {
                if d >= self.vars.count() || !seen.insert(d) {
                    continue;
                }
                if self.vars.is_argument(d) {
                    continue;
                }
                if self.var_is_mint(d) {
                    // Its own mint: owns a store and borrows nothing.  Walk through it
                    // rather than stopping, so a mint that itself views a local counts.
                    work.push(d);
                    continue;
                }
                return true;
            }
        }
        false
    }

    /// #306: rewrite a return value that views a local's store into an owned
    /// copy — `{ __ref_N = null; OpDatabase(__ref_N, kt);
    /// OpCopyRecord(<orig>, __ref_N, kt); __ref_N }`.  The returned work-ref
    /// is then NRVO-promoted by `ref_return`, so the copy lands directly in
    /// the caller-provided buffer (no extra allocation in the adopt case).
    /// Returns the work-ref var so the caller passes `[w]` to `ref_return`.
    pub(super) fn materialize_view_return(&mut self, td: u32, tail: &mut Value) -> u16 {
        let td = self.return_copy_type(td);
        let ref_tp = Type::Reference(td, Deps::none());
        let w = self.vars.delivery_work_ref(&ref_tp, &mut self.lexer);
        // A join whose arms copy a type that declares `OpCopy` is copied per arm as well: a fresh
        // arm copied WHOLE into `w` would be a second structure the rules never asked for, and the
        // lease would run on a value nothing copied (`(H-Copy-Lease)`).
        if self.return_buffer().is_none()
            || (Self::return_tail_is_join(tail) && self.return_copies_a_leasing_value(tail))
        {
            // A buffer-less return (`-> S?`) is delivered as the DbRef the tail yields, so
            // the copy is made only on the arms that VIEW something this frame frees: a
            // `null` arm stays null and an owned arm is handed up as it is (loft#1337).
            self.materialize_view_arms(td, tail, w);
        } else {
            self.materialize_return_into(td, tail, w);
        }
        w
    }

    /// The per-arm form of [`Self::materialize_return_into`]: walk the tail through its
    /// `if` arms and blocks, and rewrite exactly the leaves that view a store this frame
    /// frees — a projection rooted at a local, or a local whose deps view one (a self-dep
    /// included).  Every rewritten arm lands in the ONE work-ref `w`; only one arm runs, and
    /// an arm that was not rewritten never allocates it.
    fn materialize_view_arms(&mut self, td: u32, tail: &mut Value, w: u16) {
        match tail {
            Value::Return(inner) | Value::Drop(inner) => self.materialize_view_arms(td, inner, w),
            Value::Span(b) => self.materialize_view_arms(td, &mut b.1, w),
            Value::If(_, t, f) => {
                self.materialize_view_arms(td, t, w);
                self.materialize_view_arms(td, f, w);
            }
            Value::Block(bl) => {
                if let Some(last) = bl.operators.last_mut() {
                    self.materialize_view_arms(td, last, w);
                }
            }
            Value::Insert(ops) => {
                if let Some(last) = ops.last_mut() {
                    self.materialize_view_arms(td, last, w);
                }
            }
            leaf => {
                if !self.return_leaf_is_owned_or_null(leaf)
                    || self.return_copies_a_leasing_value(leaf)
                {
                    self.materialize_return_into(td, leaf, w);
                }
            }
        }
    }

    /// Is this return leaf something a `-> S?` return may hand up AS IT IS — a `null`, an
    /// owned local or parameter, a struct literal, or a call that mints its own store?
    ///
    /// The leaf rule of [`Self::materialize_view_arms`], stated in the direction @FR-F-Ret
    /// makes safe: everything NOT provably owned is copied.  A projection of any kind, a keyed
    /// lookup, a lifted call temporary's element, a joined value — none of these can be shown
    /// to own the store they yield, so each is copied before it escapes.  Stating the rule
    /// the other way — copy what LOOKS like a view — is what let a keyed element of an
    /// inline call's temporary slip through as an owner (the `882` poison cells).
    fn return_leaf_is_owned_or_null(&self, leaf: &Value) -> bool {
        match leaf.unspan() {
            Value::Null => true,
            Value::Var(v) => {
                *v >= self.vars.count()
                    // The leaf IS a parameter: `keep(s) -> S? { s }`.  Handing a parameter
                    // straight back is loft#1368's settled shape and the CALLER copies it, so
                    // copying here as well would only add a second one.
                    || self.vars.is_argument(*v)
                    // …but a LOCAL that views a parameter is not owned either, and it was
                    // read as owned because `return_views_local` walks PAST an argument dep
                    // (that store outlives the frame, so nothing dangles).  It
                    // aliases instead — `match p { [a, ..] => a, … }` binds the element to a
                    // local whose dep is `p`, and the view escaped into the caller, where a
                    // write through the result landed on the argument.  `@FR-F-Ret` asks for
                    // a FRESH value, not merely a non-dangling one, and the dense twin
                    // already copies through its `__retbuf` — `@FR-N-Shape` refuses that
                    // asymmetry between `-> S` and `-> S?`.
                    || !(self.return_views_local(&[*v]) || self.return_views_an_argument(&[*v]))
            }
            Value::Call(d, args) => {
                let name = self.data.def(*d).name();
                if name == "OpNullRefSentinel" && args.is_empty() {
                    return true;
                }
                // A loft-defined callee that mints its own store hands it up; one whose
                // return is tied to a passed buffer or argument does not.
                self.data.loft_defined(*d) && self.data.def(*d).return_adopts_fresh_store()
            }
            // A struct literal builds into a work-ref of this frame, which the return
            // transfers (`collect_return_sources` names it); a block that ends in anything
            // else is judged by its tail.
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|t| self.return_leaf_is_owned_or_null(t)),
            _ => false,
        }
    }

    /// `materialize_view_return` for a block used as a VALUE — the same owned-copy
    /// rewrite, but drawing its work-ref from the PASS-2-ONLY `__ref_p2_N` sequence
    /// (`Vars::work_ref_p2`), because the move-on-block-return site that calls it is
    /// guarded by `!first_pass`.  Drawing from the shared counter handed this site
    /// the name pass 1 left on the RETURN BUFFER, so the block materialised its value
    /// into the buffer the real return re-mints — and the return copied from the
    /// destroyed store, answering `null` (loft#848).  A block VALUE is not a return
    /// and has no claim on the return buffer.
    pub(super) fn materialize_view_value(&mut self, td: u32, tail: &mut Value) -> u16 {
        let ref_tp = Type::Reference(td, Deps::none());
        let w = self.vars.work_refs_p2(&ref_tp, &mut self.lexer);
        self.materialize_return_into(td, tail, w);
        w
    }

    /// Rewrite a return-site value so it lands in `w` (an existing DbRef
    /// var) as an owned copy: `{ w = null; OpDatabase(w, kt);
    /// OpCopyRecord(<orig>, w, kt); w }`.  Used with a fresh work-ref by
    /// `materialize_view_return` (#306 views) and with the fn's ONE return
    /// buffer by `ref_return`'s copy leg (a named local another return
    /// site can read must not alias the buffer, so it is copied at the
    /// return instead).
    /// The record type a return copy is made in.  A join of two nullable field reads is typed
    /// in the SLOT's spelling, `__nullable<S>`, while the value the tail yields is already the
    /// `S` read through the tag (`read_through_tag`): copied with the wrapper's layout, the
    /// payload's text and vector were read at the wrong offsets.  A copy into a return is
    /// always of the dense `S` (`@FR-L-Null-Which`).
    fn return_copy_type(&self, td: u32) -> u32 {
        self.nullable_payload_struct(td).unwrap_or(td)
    }

    /// The local `cond` proves present on the THEN path when that path is the local itself:
    /// `OpConvBoolFromRef(x)` or `!OpRefIsNull(x)` with a then arm of `x`.
    fn condition_proves_present(&self, cond: &Value, then: &Value) -> Option<u16> {
        let Value::Var(x) = then.unspan() else {
            return None;
        };
        let tested = match cond.unspan() {
            Value::Call(d, args) if args.len() == 1 => match self.data.def(*d).name() {
                "OpConvBoolFromRef" => args[0].unspan().clone(),
                "OpNot" => match args[0].unspan() {
                    Value::Call(n, inner)
                        if inner.len() == 1 && self.data.def(*n).name() == "OpRefIsNull" =>
                    {
                        inner[0].unspan().clone()
                    }
                    _ => return None,
                },
                _ => return None,
            },
            _ => return None,
        };
        matches!(tested, Value::Var(t) if t == *x).then_some(*x)
    }

    /// loft#2673, `@FR-F-Ret` — a return copy runs only where its source is not the destination: a bound
    /// join one arm of which is the local pass 1 renamed onto the buffer (`palt(p) ?? p`, the `??`
    /// temp) is already where the copy would put it on that run.  Copied anyway, `OpDatabase(w)`
    /// cleared the record and the copy read the cleared record back: a zeroed `P`, silently.  The
    /// join's deps are not known yet here, so the fact read is the one `ref_return` has: the
    /// buffer is a local the body assigns (`ret_copy_may_alias`).
    fn unless_source_is_buffer(&mut self, source: Option<u16>, w: u16, copy: Value) -> Value {
        match source {
            Some(src) => crate::data::v_if(
                self.cl("OpDistinctStore", &[Value::Var(src), Value::Var(w)]),
                copy,
                Value::Var(w),
            ),
            None => copy,
        }
    }

    /// `@FR-F-Ret` — a returned call copied into the return buffer `w` builds its answer in a
    /// buffer of this frame's own, never in `w`.  `return pass(f(x))` in an arm hands `pass` the
    /// function's buffer; the copy below then reads the answer into the store it is already in,
    /// and the local the answer is bound to frees it — the store being handed up, which the
    /// caller frees again.  A callee that may answer its argument instead makes the copy needed
    /// on that path, so the call gets a fresh buffer and the copy stays.
    ///
    /// So does a call handed another buffer this frame got from its caller (`@FR-H-FreeTwice`): the
    /// local its answer is bound to is released here, and that buffer is the caller's to release.
    fn hand_call_a_frame_buffer(&mut self, orig: &mut Value, w: u16) {
        let Value::Call(f, args) = orig.unspan_mut() else {
            return;
        };
        if (*f as usize) >= self.data.definitions.len() {
            return;
        }
        let Some(i) = self.data.def(*f).hidden_return_buffer_attr() else {
            return;
        };
        let lent =
            |b: u16| b == w || crate::keys::frame_buffer_for_call() && self.vars.is_argument(b);
        if !matches!(args.get(i).map(Value::unspan), Some(Value::Var(b)) if lent(*b)) {
            return;
        }
        let buf_tp = match self.data.def(*f).attributes()[i].typedef.base() {
            Type::Reference(c, _) => Type::Reference(*c, Deps::none()),
            Type::Enum(c, true, _) => Type::Enum(*c, true, Deps::none()),
            _ => return,
        };
        let vr = self.vars.work_refs(&buf_tp, &mut self.lexer);
        self.vars.mark_caller_hidden_buf(vr);
        args[i] = Value::Var(vr);
    }

    /// The source of [`Self::unless_source_is_buffer`]'s guard, where there is one.
    fn copy_source_may_be_buffer(&self, orig: &Value, w: u16) -> Option<u16> {
        match orig.unspan() {
            Value::Var(src)
                if (*src == w || (self.ret_copy_may_alias && !self.ret_buffer_tested_absent))
                    && crate::keys::self_copy_guard() =>
            {
                Some(*src)
            }
            _ => None,
        }
    }

    /// `@FR-F-Ret` — does `v` already deliver its record in `w` on every non-null path (a bare
    /// `Var(w)`, a `Block`/`Insert` whose tail delivers `w`, or a branch whose arms each deliver
    /// `w` or a null sentinel)?  Any other shape — a call, a projection, or a literal/local in
    /// another variable — produces its value outside `w`, so answering `false` conservatively
    /// copies it into `w`.
    fn tail_delivers_var(&self, v: &Value, w: u16) -> bool {
        match v.unspan() {
            Value::Var(x) => *x == w,
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|last| self.tail_delivers_var(last, w)),
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|last| self.tail_delivers_var(last, w)),
            Value::If(_, t, f) => {
                let t_null = self.is_null_value(t);
                let f_null = self.is_null_value(f);
                (!t_null || !f_null)
                    && (t_null || self.tail_delivers_var(t, w))
                    && (f_null || self.tail_delivers_var(f, w))
            }
            _ => false,
        }
    }

    /// Is `tail` a branch copied arm by arm: one that can yield null, or one that can LEAVE the
    /// function from inside an arm (a `return` of its own)?  Copied whole, the second had its
    /// source bound to a local first, so that the buffer was minted only on the path that copies
    /// (loft#2384), and no one answer fits that local: an arm ending in a literal or in a call
    /// hands it a buffer the frame frees, an arm ending in a view hands it the caller's record.
    /// Freed, it freed a call's buffer twice; not freed, its guarded copy of a view was nobody's.
    /// Per arm, each leaf is copied where it stands, by the lowering its own kind already has, and
    /// the buffer is minted after the arm's statements.  `LOFT_NO_RET_ARM_COPY=1` copies such a
    /// branch whole.
    fn copied_by_arm(&self, tail: &Value) -> bool {
        // A field read deferred to each instance (`TV_FIELD`) is one read: its operands name the
        // template and the receiver, and none of them is what the tail yields.
        if matches!(tail.unspan(), Value::Block(bl) if bl.name == crate::data::TV_FIELD) {
            return false;
        }
        let leaving_branch = matches!(
            tail.unspan(),
            Value::If(_, _, _) | Value::Block(_) | Value::Insert(_)
        ) && !matches!(tail.unspan(), Value::Block(bl) if bl.name == "Object")
            && {
                let mut leaves = false;
                tail.walk(&mut |n| {
                    if matches!(n, Value::Return(_)) {
                        leaves = true;
                    }
                });
                leaves
            }
            && !crate::env_once!(std::env::var_os("LOFT_NO_RET_ARM_COPY").is_some());
        leaving_branch || self.arms_yield_null(tail) || self.branch_has_nullable_leaf(tail)
    }

    pub(super) fn materialize_return_into(&mut self, td: u32, tail: &mut Value, w: u16) {
        let td = self.return_copy_type(td);
        if let Value::Return(inner) = tail {
            return self.materialize_return_into(td, inner, w);
        }
        // `@FR-F-Ret`, loft#2673 — a tail that already delivers `w` (a bare `Var(w)` or an
        // already-materialised block/branch into `w`) is where the copy would put it; copied
        // again, `OpDatabase(w)` cleared the record before `OpCopyRecord` read it back.
        if self.tail_delivers_var(tail, w) {
            return;
        }
        // A branch that can yield null is copied ARM BY ARM, and a null arm is left as it
        // is: `OpCopyRecord` of the whole branch filled `w` on the null path too, so
        // `{ r = S {…}; if ok { r } else { null } }` answered a default record where it
        // held none (@FR-F-Block, @FR-N-Join: the branch is `S?`, loft#1722).  Only one arm runs, so
        // every copying arm shares the one `w`, as `materialize_view_arms`' do.  So is a
        // branch with an arm that is a NULLABLE local (`match w { Pn { p } => p, _ => … }`
        // with `p: Pt?`): the whole copy filled `w` where `p` held nothing, so a `-> Pt?`
        // answered a record for an absent field once it took the buffer (loft#1934); per
        // arm, that leaf takes the present-only copy below.
        if self.copied_by_arm(tail) {
            self.state_route("materialize_return_into=arms");
            match tail {
                Value::Span(b) => self.materialize_return_into(td, &mut b.1, w),
                Value::If(c, t, f) => {
                    // `@FR-N-Road` — a then arm that is the very local the condition tested
                    // present (a discharge's `if OpConvBoolFromRef(__ncc_N) __ncc_N else …`)
                    // is proven present there: its copy takes no absence test.  The test it
                    // had answered the sentinel on a path that cannot run, and that dead
                    // null arm kept `(R-ValueRecord)` off every `return v[i]?` of a record.
                    let proven = self.condition_proves_present(c, t);
                    let outer = std::mem::replace(&mut self.ret_proven_present, proven);
                    self.materialize_return_into(td, t, w);
                    self.ret_proven_present = outer;
                    self.materialize_return_into(td, f, w);
                }
                Value::Block(bl) => {
                    if let Some(last) = bl.operators.last_mut() {
                        self.materialize_return_into(td, last, w);
                    }
                    // The block now yields `w` or null, no longer a view of its local.
                    if matches!(bl.result.base(), Type::Reference(_, _)) {
                        bl.result = Type::Reference(td, Deps::frame1(w));
                    }
                }
                Value::Insert(ops) => {
                    if let Some(last) = ops.last_mut() {
                        self.materialize_return_into(td, last, w);
                    }
                }
                // A null leaf hands up the sentinel it already is.
                _ => {}
            }
            return;
        }
        self.state_route("materialize_return_into=whole");
        let kt = self.data.def(td).known_type();
        let copy_d = self.data.def_nr("OpCopyRecord");
        let mut orig = std::mem::replace(tail, Value::Null);
        self.hand_call_a_frame_buffer(&mut orig, w);
        // A source that may be nothing but cannot be RE-READ, because a user call is in it
        // (loft#2006), is read once into a local first, and the copy tests that local.
        let bind = self.bind_return_source(td, &mut orig);
        let bind = bind.or_else(|| self.bind_leaving_source(td, &mut orig));
        // A NULLABLE local as the source (`cur: Node?` after a walk) may hold nothing, and
        // `OpCopyRecord` of a null source leaves the destination an allocated EMPTY record —
        // presence standing in for absence.  Copy only where the source is present; the
        // absent arm hands up the sentinel (loft#1337).
        // A stored `reference<T>?` read (`h.link`, loft#1977) is the same: absent when the
        // field holds null, so a `-> S?` copies it only where present.  The read is pure, so
        // the test re-reads it.
        // A local typed DENSE can hold nothing too (`@FR-N-Store`: a `null` handed to a dense
        // parameter is held by it, and a bind of that parameter copies the null), so the
        // copy tests every local it is of, whatever the local and the function are typed
        // (`@FR-N-Road`).
        let absent_guard = match orig.unspan() {
            // Proven present by the branch this copy stands in (`condition_proves_present`).
            Value::Var(v) if self.ret_proven_present == Some(*v) => None,
            Value::Var(v) if self.record_local_may_be_absent(*v) => Some(Value::Var(*v)),
            // A local the binds above read the source into holds what a call answered, which
            // may be nothing whatever the local is typed (a join arm's work ref is dense).
            Value::Var(v) if bind.is_some() => Some(Value::Var(*v)),
            // A FIELD of a record that may be absent is absent with it (loft#2006).  The read
            // is pure, so the test re-reads it.
            // So is an element or a keyed entry that is not there, and anything read off one.
            // The re-read is safe only where no user call is in it.
            // Every other source is tested unless it is PROVEN present (`@FR-N-Road`): the
            // question is asked that way round because the two mistakes do not cost the same —
            // a test too many is one branch, a test too few is an EMPTY record handed up for an
            // absent value.  An element read has two spellings (`OpGetVector`, `OpVectorRef`)
            // and a branch arm wraps its read in a block; a list of the shapes that may be
            // absent missed both.  The re-read is safe only where no user call is in it; a
            // source with one was bound above.  Guard:
            // `tests/scripts/2561-a-record-copied-out-of-a-view-is-absent-where-its-source-is.loft`.
            _ if !self.ir_has_user_call(&orig) && !self.copy_source_is_present(&orig) => {
                Some(orig.clone())
            }
            _ => None,
        };
        let self_source = self.copy_source_may_be_buffer(&orig, w);
        let copy = crate::data::v_block(
            vec![
                crate::data::v_set(w, Value::Null),
                self.cl("OpDatabase", &[Value::Var(w), Value::Int(i32::from(kt))]),
                Value::Call(copy_d, vec![orig, Value::Var(w), Value::Int(i32::from(kt))]),
                Value::Var(w),
            ],
            Type::Reference(td, Deps::frame1(w)),
            "materialized_view_return",
        );
        let copy = self.unless_source_is_buffer(self_source, w, copy);
        let tested = match absent_guard {
            Some(v) => crate::data::v_if(
                self.cl("OpRefIsNull", &[v]),
                self.cl("OpNullRefSentinel", &[]),
                copy,
            ),
            None => copy,
        };
        *tail = match bind {
            Some(set) => crate::data::v_block(
                vec![set, tested],
                Type::Reference(td, Deps::frame1(w)),
                "return_source",
            ),
            None => tested,
        };
        // @PLN130 — parser-emitted materialisation: `return f.field` must publish an OWNED
        // record, not a view into a frame-local. See `ParserMaterialise`.
        crate::copy_manifest::record(
            &self.data,
            self.context,
            w,
            kt,
            crate::copy_manifest::Origin::ParserMaterialise,
        );
    }

    /// The work-ref that carries a return site's VALUE: for a tail call,
    /// the `Var` in the callee's hidden heap-buffer argument slot; for a
    /// plain `Var` tail, the var itself.  Only this ref may bind to the
    /// fn's ONE return buffer — an INNER call's ref (`return wrap(mk(x))`
    /// has two) must stay a plain local, or the outer call's destination
    /// would alias its own argument (the callee's buffer clear then frees
    /// the record the argument still views).
    /// @PLN25 single-payload — is the return body-tail the `__nullable<S>` → dense `S`
    /// unwrap (now a payload sub-ref `OpGetField`, see `unwrap_source_is_nullable`)?  Such
    /// a tail's dense type doesn't match the still-`Enum` tail type `t`, so the type-keyed
    /// `ref_return` branches miss it and the default epilogue demotes it to `return null`.
    /// When this holds, `materialize_view_return` copies the viewed `S` into an owned buffer
    /// and promotes that — the #306 view-return shape.  Gate-off-inert.
    pub(super) fn tail_is_nullable_unwrap(&self, tail: &Value) -> bool {
        match tail.unspan() {
            Value::Return(inner) => self.tail_is_nullable_unwrap(inner),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|t| self.tail_is_nullable_unwrap(t)),
            // Single-payload: the `__nullable<S>` → dense `S` unwrap is now a payload
            // SUB-REF `OpGetField(<__nullable<S> value>, payload_offset, S_kt)` (the convert
            // emits it via `get_val`).  Materialise it — copy the viewed `S` into the return
            // buffer so the result is OWNED, not a dangling view into the caller's container —
            // ONLY when the unwrap source is a LOCAL (`Var`, e.g. `return chosen`) or a
            // materialised sub-expression (`Block`/`If`, e.g. `return v[i] ?? d`'s ncc block).
            // A direct `v[i]` index source is the sole returnable that the default epilogue
            // returns correctly; materialising it would NRVO-rename the work-ref onto the
            // caller's buffer and re-`OpDatabase` it → free-list corruption.  The
            // source-is-`__nullable<S>` check distinguishes the unwrap from an ordinary
            // struct-field read (whose source is a dense struct, not the synth enum).
            Value::Call(d, args) => {
                self.data.def(*d).name() == "OpGetField"
                    && args
                        .first()
                        .is_some_and(|s| self.unwrap_source_is_nullable(s))
            }
            _ => false,
        }
    }

    /// Is `src` a `__nullable<S>` value (the source of a payload-unwrap `OpGetField`)?
    /// Only a LOCAL (`Var`), a materialised `Block`/`If` tail qualifies — a direct
    /// index/call source returns `false` so its unwrap is NOT materialised (see
    /// `tail_is_nullable_unwrap`).  Gate-off-inert (no `__nullable<>` type exists).
    fn unwrap_source_is_nullable(&self, src: &Value) -> bool {
        let tp = match src.unspan() {
            Value::Var(v) => self.vars.tp(*v).clone(),
            Value::Block(bl) => bl.result.clone(),
            Value::If(_, t, _) => return self.unwrap_source_is_nullable(t),
            _ => return false,
        };
        matches!(&tp, Type::Enum(d, _, _) | Type::Reference(d, _)
            if self.data.def(*d).name().starts_with("__nullable<"))
    }

    /// #416 — does the tail's OUTERMOST `if`/`match` have a DIRECT `null` arm
    /// (`{ if b { [..] } else { null } }`)? Such a return is nullable, and the
    /// per-arm `__retbuf` materialise must not fire for it (it would force an
    /// owned-buffer return type onto a path that yields null — the native
    /// nullable-vector miscompile). An exhaustive `match`'s default-null is NESTED
    /// (the inner-most else after the variant tests), so it is not a direct arm and
    /// such a match still materialises. Only the outermost branch's arms are
    /// inspected — descending would also catch the unreachable match default.
    pub(super) fn tail_if_has_null_arm(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Return(i) | Value::Drop(i) => self.tail_if_has_null_arm(i),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|x| self.tail_if_has_null_arm(x)),
            Value::Insert(ops) => ops.last().is_some_and(|x| self.tail_if_has_null_arm(x)),
            Value::If(_, t, f) => self.arm_is_null(t) || self.arm_is_null(f),
            _ => false,
        }
    }

    /// How many LEAF arms of this branch tail deliver a value rather than the null
    /// sentinel?  The promotion can rename exactly ONE local onto the caller's return
    /// buffer, so a tail with two or more of these has arms that must MATERIALISE into
    /// the buffer instead — the alternative is a store the callee returns and neither
    /// side frees (loft#1098).  Counts through nested `If`s, which is how a `match`
    /// lowers, so an else-if chain and a `match` answer alike.
    pub(super) fn tail_nonnull_arm_count(&self, v: &Value) -> usize {
        if self.arm_is_null(v) {
            return 0;
        }
        match v.unspan() {
            Value::Return(i) | Value::Drop(i) => self.tail_nonnull_arm_count(i),
            Value::Block(bl) => bl
                .operators
                .last()
                .map_or(0, |x| self.tail_nonnull_arm_count(x)),
            Value::Insert(ops) => ops.last().map_or(0, |x| self.tail_nonnull_arm_count(x)),
            Value::If(_, t, f) => self.tail_nonnull_arm_count(t) + self.tail_nonnull_arm_count(f),
            _ => 1,
        }
    }

    /// May record local `v` hold nothing when a return copies it?  A local typed `τ?` may.
    /// One typed dense may too (`@FR-N-Store`), where a null can have reached it: a record
    /// PARAMETER holds the `null` it was handed; an OWNED local (no dep) is a copy of some
    /// value or the result of a call, either of which may be nothing; and a local that views
    /// another RECORD is what that record is.  A local that views a COLLECTION is an element
    /// read, absent where the element is not there: `(N-Index)` types a CONSTANT index
    /// non-null by contract, and an overrun is still null at run time (`@C80`), so
    /// `r = v[0]; r` in a `-> S?` answers null for an empty `v` (`@FR-N-Road`).
    /// `LOFT_NO_ELEMENT_VIEW_ABSENT=1` answers present again.  A literal's own buffer is
    /// asked by nobody
    /// ([`Self::branch_has_nullable_leaf`] and the copy stop at an `Object` block).  A local
    /// typed by a template's TYPE VARIABLE is asked only where it is written `T?`: its
    /// instance may be a tuple, whose test is not the record's.
    fn record_local_may_be_absent(&self, v: u16) -> bool {
        fn asks(p: &Parser, v: u16, seen: &mut Vec<u16>) -> bool {
            let tp = p.vars.tp(v);
            if matches!(tp, Type::Optional(_)) {
                return true;
            }
            let record = matches!(tp.base(), Type::Reference(d, _)
                if !p.data.is_type_var_placeholder(*d) && tp.heap_def_nr().is_some());
            // A view of a collection's element may be absent (`r = v[0]` past the end) —
            // except a loop's own element, which the loop only binds to one that exists.
            // So may the item a generator's look answered (`x = peek(g)`, `@FR-I-Peek`): it is
            // null once the generator has ended.
            if !seen.is_empty()
                && (crate::parser::vectors::is_collection(tp.base())
                    || matches!(tp.base(), Type::Iterator(_, _, _)))
                && !crate::keys::element_view_present()
                && !seen.first().is_some_and(|&root| p.vars.was_loop_var(root))
            {
                return true;
            }
            if !record || seen.contains(&v) {
                return false;
            }
            seen.push(v);
            if p.vars.is_argument(v) {
                return true;
            }
            let deps = tp.depend();
            deps.is_empty() || deps.iter().any(|d| asks(p, *d, seen))
        }
        asks(self, v, &mut Vec::new())
    }

    /// May the SOURCE of a whole-record copy be absent: a record local that may hold nothing
    /// ([`Self::record_local_may_be_absent`]), or a FIELD PATH rooted at one — an inline
    /// field of a record that is not there is not there (`o.inner` of a null `o`).  So is
    /// what a read answers (`OpGet…`: an element out of range, a keyed entry that is not
    /// there, a stored reference that holds none) and what a user CALL answers, and
    /// anything read off either (loft#2006).  Whether the copy may RE-READ the source to
    /// test it is a second question, [`Self::bind_return_source`]'s.
    fn copy_source_may_be_absent(&self, src: &Value) -> bool {
        match src.unspan() {
            Value::Var(v) => self.record_local_may_be_absent(*v),
            Value::Call(d, args) if *d == self.data.def_nr("OpGetField") && args.len() == 3 => {
                self.copy_source_may_be_absent(&args[0])
            }
            Value::Call(d, _) => {
                let def = self.data.def(*d);
                let name = def.name();
                // A generator's look or step answers null once it has ended (`@FR-G-Next`).
                name.starts_with("OpGet")
                    || matches!(name, "OpCursorPeek" | "OpCoroutineNext")
                    || (!name.starts_with("Op") && def.returned().heap_def_nr().is_some())
            }
            _ => false,
        }
    }

    /// Is local `d` a record or a record enum, read through `τ?` (`@FR-N-Shape`)?
    pub(super) fn names_a_record(&self, d: u16) -> bool {
        matches!(
            self.vars.tp(d).base(),
            Type::Reference(_, _) | Type::Enum(_, true, _)
        )
    }

    /// loft#2006 — read a return copy's SOURCE once, where a user call in it forbids the
    /// re-read its test would be: a read path whose ROOT is a user call binds that call to an
    /// owned local first (`_ret_root_N = f(x)`, the spelling `d = f(x); return d.inner`),
    /// and a read path with a user call elsewhere (an index: `w[next(c)].a`) is read once
    /// into a `τ?` handle that views what it reads (`_ret_src_N`).  `src` is rewritten to
    /// read the local, and the bind is answered for the caller to put first.  Pass 2 only,
    /// and never in a generic template, whose instance may hold a tuple: nothing is bound
    /// there, and such a source stays a bare copy.
    fn bind_return_source(&mut self, td: u32, src: &mut Value) -> Option<Value> {
        let read = |p: &Parser, v: &Value| matches!(v.unspan(), Value::Call(d, args) if !args.is_empty() && p.is_record_read(*d));
        if self.first_pass
            || matches!(self.data.def(self.context).def_type(), DefType::Generic)
            || self.data.is_type_var_placeholder(td)
            || !self.ir_has_user_call(src)
        {
            return None;
        }
        // A branch ARM wraps its read in a block (`if c { f(x)[i] } else { null }`): the block
        // is a view of what its deps name, read once into a handle as a lifted container is.
        //
        // Only where the arm's value IS a read.  An arm that answers a call's own result
        // (`{ …; fresh(v) }`) owns that store, and the deps on its block are the JOIN's — the
        // other arm's view — so bound as a view here the result was released by nobody
        // (`@FR-O-Complete`).
        fn arm_tail(v: &Value) -> &Value {
            match v.unspan() {
                Value::Block(bl) => bl.operators.last().map_or(v, arm_tail),
                Value::Insert(ops) => ops.last().map_or(v, arm_tail),
                _ => v,
            }
        }
        if let Value::Block(bl) = src.unspan()
            && !bl.result.depend().is_empty()
            && !Self::copy_source_is_a_literal(src)
            && read(self, arm_tail(src))
        {
            let tp = Type::Optional(Box::new(Type::Reference(
                td,
                Deps::frame(bl.result.depend()),
            )));
            let v = self.create_unique("_ret_src", &tp);
            self.vars.defined(v);
            let path = std::mem::replace(src, Value::Var(v));
            return Some(crate::data::v_set(v, path));
        }
        // A bare user call (`find(t.right, k)` as the tail of a `-> S?`) is the read path of
        // length zero: rooted at the call, it binds the same way, and the copy tests what the
        // call answered.  Copied untested, a callee's `null` became a record of defaults
        // (@PLN236 P2-D2, `@FR-N-Road`: a whole-record copy tests its source).
        // Only a callee answering `S?`: a dense answer may be a view of an argument (`_ => n`),
        // which a local bound here would own and release (O-Borrow-Final 2660b), and it is
        // not the absent answer this binds for.
        let call_test = !crate::env_once!(std::env::var_os("LOFT_NO_RET_CALL_TEST").is_some());
        // The same call through a function VALUE (`return f(n)`, `f: fn(integer) -> S?`): its
        // answer may be absent the same way, and the slot's type says so where a definition
        // cannot.
        if call_test && let Some(Type::Optional(_)) = self.value_call_answer(src) {
            let tp = self.value_call_answer(src).map(Type::without_deps)?;
            let v = self.create_unique("_ret_root", &tp);
            self.vars.defined(v);
            let call = std::mem::replace(src, Value::Var(v));
            return Some(crate::data::v_set(v, call));
        }
        let bare_call = matches!(src.unspan(), Value::Call(d, _)
            if !self.data.def(*d).name().starts_with("Op")
                && matches!(self.data.def(*d).returned(), Type::Optional(_)))
            && call_test;
        if !bare_call && !read(self, src) {
            return self.bind_call_block_source(td, src);
        }
        // The root of the read path: the first operand of each read, down to what it reads.
        fn root_of<'a>(p: &Parser, v: &'a Value) -> &'a Value {
            match v.unspan() {
                Value::Call(d, args) if !args.is_empty() && p.is_record_read(*d) => {
                    root_of(p, &args[0])
                }
                other => other,
            }
        }
        fn replace_root(p: &Parser, v: &mut Value, with: Value) -> Value {
            match v.unspan_mut() {
                Value::Call(d, args) if !args.is_empty() && p.is_record_read(*d) => {
                    replace_root(p, &mut args[0], with)
                }
                other => std::mem::replace(other, with),
            }
        }
        match root_of(self, src) {
            Value::Call(d, _) if !self.data.def(*d).name().starts_with("Op") => {
                let tp = self.data.def(*d).returned().without_deps();
                tp.heap_def_nr()?;
                let v = self.create_unique("_ret_root", &tp);
                self.vars.defined(v);
                let call = replace_root(self, src, Value::Var(v));
                Some(crate::data::v_set(v, call))
            }
            Value::Var(r) => {
                let r = *r;
                let tp = Type::Optional(Box::new(Type::Reference(td, Deps::frame1(r))));
                let v = self.create_unique("_ret_src", &tp);
                self.vars.defined(v);
                let path = std::mem::replace(src, Value::Var(v));
                Some(crate::data::v_set(v, path))
            }
            // A LIFTED container (`f(x)[i]`, `f(x).xs[i]`: the call bound to a temporary inside
            // an `inline_container` or an `inline ref copy` block) is a root of the same kind:
            // the temporary owns the store, so the path is read once into a handle that views
            // it, and the copy tests that handle.
            Value::Block(bl) if !bl.result.depend().is_empty() => {
                let tp = Type::Optional(Box::new(Type::Reference(
                    td,
                    Deps::frame(bl.result.depend()),
                )));
                let v = self.create_unique("_ret_src", &tp);
                self.vars.defined(v);
                let path = std::mem::replace(src, Value::Var(v));
                Some(crate::data::v_set(v, path))
            }
            _ => None,
        }
    }

    /// Is `v` a written `null` as a function's tail lowers it: a bare `Null`, the reference
    /// sentinel, or a `…FromNull()` conversion?  Asked of a TAIL only, never of lowered code
    /// inside a construct, so the sentinel cannot be a comprehension's loop; anything else
    /// answers no and the tail takes the delivery it took before.
    pub(super) fn is_null_value(&self, v: &Value) -> bool {
        Self::written_null(&self.data, v)
    }

    /// A body's last statement that answers `null`: the value itself, or a `return` of it
    /// (`fn f() -> vector<T>? { return null; }`, whose block is typed by the `return`).
    pub(super) fn is_null_exit(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Return(x) => self.is_null_value(x),
            x => self.is_null_value(x),
        }
    }

    /// [`Self::is_null_value`] where only the definitions are at hand.
    pub(super) fn written_null(data: &crate::data::Data, v: &Value) -> bool {
        match v.unspan() {
            Value::Null => true,
            Value::Call(d, a) if a.is_empty() => {
                let n = data.def(*d).name();
                n == "OpNullRefSentinel" || (n.starts_with("OpConv") && n.ends_with("FromNull"))
            }
            _ => false,
        }
    }

    /// A return copy's source that is a BLOCK answering a call's result is split so the copy
    /// can test it (@PLN236 P2-D2's `if`-arm form; copied untested, a callee's `null` became
    /// a record whose tag is 0, which a bound `== null` read as null and the call in place did
    /// not, P2-D3):
    /// - a block whose tail is a VARIABLE (the arm a join gives an owner, `{ __ref_1 = f(x,
    ///   __ref_1); __ref_1 }`) runs as a statement and the variable is the source — its owner
    ///   already releases the store, so nothing new holds it;
    /// - a block whose tail is the bare call of a `-> S?` reads the call once into a `τ?`
    ///   local that OWNS its answer, since nobody else holds it (a dense callee may answer a
    ///   view of its argument, and is not the absent answer this is for).
    ///
    /// - a block whose tail is a JOIN (a `??`) reads into a local that only views it.
    ///
    /// Any other block answers `None` and the copy stays as it was.  `LOFT_NO_RET_CALL_TEST=1`.
    fn bind_call_block_source(&mut self, td: u32, src: &mut Value) -> Option<Value> {
        fn tail(v: &Value) -> &Value {
            match v.unspan() {
                Value::Block(bl) => bl.operators.last().map_or(v, tail),
                Value::Insert(ops) => ops.last().map_or(v, tail),
                _ => v,
            }
        }
        /// Take the tail variable out of the innermost block that ends in it.
        fn take_tail_var(v: &mut Value) -> Option<u16> {
            let Value::Block(bl) = v.unspan_mut() else {
                return None;
            };
            match bl.operators.last().map(Value::unspan) {
                Some(Value::Var(w)) => {
                    let w = *w;
                    bl.operators.pop();
                    bl.result = Type::Void;
                    Some(w)
                }
                Some(Value::Block(_)) => {
                    let w = take_tail_var(bl.operators.last_mut()?)?;
                    bl.result = Type::Void;
                    Some(w)
                }
                _ => None,
            }
        }
        if !matches!(src.unspan(), Value::Block(_))
            || Self::copy_source_is_a_literal(src)
            || crate::env_once!(std::env::var_os("LOFT_NO_RET_CALL_TEST").is_some())
        {
            return None;
        }
        match tail(src) {
            Value::Var(_) => {
                let mut run = src.clone();
                let w = take_tail_var(&mut run)?;
                *src = Value::Var(w);
                Some(run)
            }
            Value::Call(d, _)
                if !self.data.def(*d).name().starts_with("Op")
                    && matches!(self.data.def(*d).returned(), Type::Optional(_)) =>
            {
                let tp = Type::Optional(Box::new(Type::Reference(td, Deps::default())));
                let v = self.create_unique("_ret_src", &tp);
                self.vars.defined(v);
                let path = std::mem::replace(src, Value::Var(v));
                Some(crate::data::v_set(v, path))
            }
            // A JOIN as the tail — a `??` block (`hit(c, k) ?? find(c.next, k)`) — answers an
            // arm another variable owns (its subject temp, an arm's work ref), so the local
            // only VIEWS it and is never freed.
            Value::If(..) => {
                let deps = match src.unspan() {
                    Value::Block(bl) => bl.result.depend(),
                    _ => Vec::new(),
                };
                let tp = Type::Optional(Box::new(Type::Reference(td, Deps::frame(deps))));
                let v = self.create_unique("_ret_src", &tp);
                self.vars.defined(v);
                self.vars.set_skip_free(v);
                let path = std::mem::replace(src, Value::Var(v));
                Some(crate::data::v_set(v, path))
            }
            _ => None,
        }
    }

    /// Is `d` a READ of a record out of a place — a field, an element, a keyed entry, a child
    /// record?  An element read has two spellings (`OpGetVector` with the element's size,
    /// `OpVectorRef` without), so the question is asked of the notion, not of a name's prefix.
    fn is_record_read(&self, d: u32) -> bool {
        self.data.def(d).name().starts_with("OpGet")
            || crate::use_analysis::is_projection_op(&self.data, d)
    }

    /// Is a return copy's source PROVEN present: a literal, a local that
    /// [`Self::record_local_may_be_absent`] clears, or an inline field path rooted at such a
    /// local — bare, or as the value of a block that holds nothing else (a branch arm's
    /// `{ code }`)?  Everything else may be absent: an element, a keyed entry, a child record,
    /// a call's answer, and whatever is read off one.
    fn copy_source_is_present(&self, src: &Value) -> bool {
        match src.unspan() {
            Value::Var(v) => !self.record_local_may_be_absent(*v),
            // An inline FIELD of a record that is there is there (`e.value` of a loop's `e`).
            Value::Call(d, args) if *d == self.data.def_nr("OpGetField") && args.len() == 3 => {
                self.copy_source_is_present(&args[0])
            }
            Value::Block(bl) if bl.name == "Object" => true,
            Value::Block(bl) if bl.operators.len() == 1 => {
                self.copy_source_is_present(&bl.operators[0])
            }
            _ => Self::copy_source_is_a_literal(src),
        }
    }

    /// Is a return copy's source a record LITERAL — the one source that cannot be absent?
    fn copy_source_is_a_literal(src: &Value) -> bool {
        match src.unspan() {
            Value::Block(bl) if bl.name == "Object" => true,
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(Self::copy_source_is_a_literal),
            Value::Insert(ops) => ops.last().is_some_and(Self::copy_source_is_a_literal),
            _ => false,
        }
    }

    /// loft#2384 — run a return copy's SOURCE before its buffer is minted when the source can
    /// LEAVE the function first: a `match` arm or a block with a `return` of its own.  The copy
    /// mints the buffer, then copies the source into it, so a `return` inside the source left
    /// that mint behind — the buffer is a parameter, so no free on the return path names it,
    /// and the caller frees only the result it is handed (`@FR-O-Complete`).  The source is
    /// read into a local (`_ret_src_N`) and the copy reads that, so only the path that copies
    /// mints.  A source with deps is a view, never freed (its owner releases what it views);
    /// one without owns its store, which the frame's exit releases.  A BRANCH that can leave
    /// is not bound here: `materialize_return_into` copies it arm by arm.
    fn bind_leaving_source(&mut self, td: u32, src: &mut Value) -> Option<Value> {
        if self.first_pass
            || matches!(self.data.def(self.context).def_type(), DefType::Generic)
            || self.data.is_type_var_placeholder(td)
        {
            return None;
        }
        let mut leaves = false;
        src.walk(&mut |n| {
            if matches!(n, Value::Return(_)) {
                leaves = true;
            }
        });
        if !leaves {
            return None;
        }
        let deps = match src.unspan() {
            Value::Block(bl) => bl.result.depend(),
            _ => Vec::new(),
        };
        // A source with no deps answers a store of its own (a call's fresh record,
        // `v_if(lc.code, …)` after the arm's early `return`): the local OWNS it, and the
        // frame's exit releases it after the copy.  Never freed, it leaked one record per
        // pass (the self-hosted elaborator's `pattern_cond`).  `LOFT_NO_RET_SRC_OWNS=1`
        // keeps every source a view.
        // Not an arm ending in a LITERAL: its record lies in the literal's own buffer, which the
        // frame releases — freed by the local too, it was freed twice.
        fn tail_is_literal(v: &Value) -> bool {
            match v.unspan() {
                Value::Block(bl) if bl.name == "Object" => true,
                Value::Block(bl) => bl.operators.last().is_some_and(tail_is_literal),
                Value::Insert(ops) => ops.last().is_some_and(tail_is_literal),
                Value::If(_, t, f) => tail_is_literal(t) || tail_is_literal(f),
                _ => false,
            }
        }
        let owns = deps.is_empty()
            && !tail_is_literal(src)
            && !crate::env_once!(std::env::var_os("LOFT_NO_RET_SRC_OWNS").is_some());
        let tp = Type::Optional(Box::new(Type::Reference(td, Deps::frame(deps))));
        let v = self.create_unique("_ret_src", &tp);
        self.vars.defined(v);
        if !owns {
            self.vars.set_skip_free(v);
        }
        let path = std::mem::replace(src, Value::Var(v));
        Some(crate::data::v_set(v, path))
    }

    /// Is `v` a BRANCH (or a block) one of whose arms ends in a local typed `τ?` — a leaf that
    /// may hold nothing at run time though it is no `null` literal?  A bare local is not asked
    /// (its own copy guards it); the arms of an `if` / `match` are, through their block and
    /// insert tails.
    fn branch_has_nullable_leaf(&self, v: &Value) -> bool {
        fn leaf(p: &Parser, v: &Value) -> bool {
            match v.unspan() {
                // A record local is such a leaf whatever its type: a dense one can hold the
                // `null` its parameter was handed (`@FR-N-Store`).
                // …and so is a field path rooted at one.
                Value::Var(_) | Value::Call(_, _) => p.copy_source_may_be_absent(v),
                // A literal's block ends in the buffer it just built, which is there.
                Value::Block(bl) if bl.name == "Object" => false,
                Value::Block(bl) => bl.operators.last().is_some_and(|x| leaf(p, x)),
                Value::Insert(ops) => ops.last().is_some_and(|x| leaf(p, x)),
                Value::If(_, t, f) => leaf(p, t) || leaf(p, f),
                _ => false,
            }
        }
        // A BLOCK ending in one is asked too — a `match` arm is `{ _mv_p = …; _mv_p }`, and
        // its local is assigned INSIDE the block, so only a copy of the block's own tail can
        // test it (a guard around the whole block would read it before the assignment).
        match v.unspan() {
            Value::If(_, t, f) => leaf(self, t) || leaf(self, f),
            Value::Block(bl) if bl.name == "Object" => false,
            Value::Block(bl) => bl.operators.last().is_some_and(|x| leaf(self, x)),
            Value::Insert(ops) => ops.last().is_some_and(|x| leaf(self, x)),
            _ => false,
        }
    }

    /// Can this LOWERED value's tail be a direct null — a null leaf reached through its
    /// blocks and the arms of its branches?  The question `materialize_return_into` asks
    /// before it copies.  [`Self::branch_yields_null`] asks it of a join's arms as they are
    /// parsed and does not know the `OpNullRefSentinel` a record's null arm has lowered to
    /// by now.  A nullable LOCAL is not counted: that copy guards it by itself.
    fn arms_yield_null(&self, v: &Value) -> bool {
        if self.arm_is_null(v) {
            return true;
        }
        match v.unspan() {
            Value::Block(bl) => bl.operators.last().is_some_and(|x| self.arms_yield_null(x)),
            Value::Insert(ops) => ops.last().is_some_and(|x| self.arms_yield_null(x)),
            Value::If(_, t, f) => self.arms_yield_null(t) || self.arms_yield_null(f),
            _ => false,
        }
    }

    /// Does this branch arm reduce to a `null` value (descending through the arm's
    /// block/insert tail)? A `null` vector arm lowers to `{ OpNullRefSentinel() }`,
    /// not a bare `Value::Null`, so both forms count. A nested `if` arm is NOT null
    /// — that's how enc's nested match-default is distinguished from maybe's direct
    /// `else null`.
    ///
    /// A `Return`/`Drop` wrapper is deliberately NOT descended: the question is what this
    /// value hands to the JOIN, and a `return` hands it nothing — it leaves the function.
    /// The `scopes`-side siblings (`is_null_terminal`, `return_has_null_arm`) ask the same
    /// null question about a return EXPRESSION, where that wrapper is the subject rather
    /// than an escape, and pass through it.
    fn arm_is_null(&self, v: &Value) -> bool {
        match v.unspan() {
            Value::Null => true,
            Value::Call(d, _) => *d == self.data.def_nr("OpNullRefSentinel"),
            Value::Block(bl) => bl.operators.last().is_some_and(|x| self.arm_is_null(x)),
            Value::Insert(ops) => ops.last().is_some_and(|x| self.arm_is_null(x)),
            _ => false,
        }
    }

    /// #425 — if the return tail is a projection of a container held by a variable
    /// (a struct/enum FIELD `OpGetField(Var(base), …)`, or a TUPLE element
    /// `TupleGet(base, i)`, possibly wrapped in `Return`/`Block`), return the base var
    /// being projected. Used to decide whether the projected value's record is locally
    /// owned (and freed at scope exit) or caller-owned (a parameter).
    ///
    /// A tuple element is the same question in a different spelling: the read is a
    /// `Value` VARIANT rather than an op call, so it carries its base as a var NUMBER
    /// and never appears as `Call(OpGetField, [Var(base), …])`. Both spellings must
    /// answer, because the caller acts on the projection, not on how it is written.
    pub(super) fn return_field_base_var(&self, tail: &Value) -> Option<u16> {
        match tail.unspan() {
            Value::Return(inner) | Value::Drop(inner) => self.return_field_base_var(inner),
            Value::TupleGet(base, _) => Some(*base),
            Value::Block(bl) => bl
                .operators
                .last()
                .and_then(|t| self.return_field_base_var(t)),
            Value::Insert(ops) => ops.last().and_then(|t| self.return_field_base_var(t)),
            Value::Call(d, args) if *d == self.data.def_nr("OpGetField") => {
                match args.first().map(Value::unspan) {
                    Some(Value::Var(b)) => Some(*b),
                    // @PLN85 (the chained field-of-local face) — a CHAINED
                    // projection (`return t.inner.value`) roots at the inner
                    // chain's base var (the #488/#489 recursion pattern).
                    // Single-hop-only here let the NRVO rename take `t` as
                    // the promotion candidate: the buffer was renamed onto
                    // the container local, the tail was DISCARDED, and
                    // native returned the typed null (interp survived via
                    // the eval-stack channel — a silent backend divergence
                    // LOFT_POISON made loud).
                    Some(inner @ Value::Call(bd, _)) if *bd == self.data.def_nr("OpGetField") => {
                        self.return_field_base_var(inner)
                    }
                    // An inline-ref capture block in base position
                    // (`mk().inner` captured to an owned `w` copy) roots at
                    // the block's tail var.
                    Some(inner @ (Value::Block(_) | Value::Insert(_))) => {
                        self.return_field_base_var(inner).or_else(|| {
                            if let Value::Block(bl) = inner
                                && let Some(Value::Var(w)) = bl.operators.last().map(Value::unspan)
                            {
                                Some(*w)
                            } else {
                                None
                            }
                        })
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// #425 sibling — is the return tail a heap-field projection of an INLINE
    /// CALL result (`return mk().value`), as opposed to a named local
    /// (`return d.value`)?  The base `mk()` is an owned temporary that scope
    /// analysis lifts to a `__lift_N` local and frees at scope exit; the
    /// projected sub-ref is a VIEW into it, so returning the projection as-is
    /// makes the buffer dangle (native re-reads the freed store → null
    /// sentinel; the `bound_field` workaround `t = mk(); return t.value`
    /// dodges it because the named local reaches `ref_return`'s copy leg).
    /// Returns `true` only for a DIRECT `OpGetField(Call(fn,…), …)` whose base
    /// is a plain function call — NOT a chained projection (`mk().a.b`, whose
    /// intermediate `Reference` is already materialised into a work-ref) and
    /// NOT a `Var`/parameter base (handled by `return_field_base_var`).  The
    /// caller copies the projected field into `__retbuf` via
    /// `materialize_view_return` so the field's record survives the lift's
    /// free — the same owned-copy `return d.value` already performs.
    /// @PLN85 2d — the tail delivers a fresh owned text from a NATIVE text-dest CALL,
    /// either as a bare `<call>` or an explicit `return <call>`.  `parse_block` binds
    /// it to a synthetic local so it promotes to a hidden `&text` caller buffer (the
    /// clean rebind shape).  Same predicate as `wrap_value_text_dest`; a forwarded
    /// USER fn is already promoted (excluded).  Peels `Span`/`Return`.
    pub(super) fn native_text_call_tail(&self, tail: &Value) -> bool {
        match tail.unspan() {
            Value::Call(op, _) => {
                let def = self.data.def(*op);
                crate::text_calls::is_text_dest_def(def) || self.crosses_text_bridge(*op)
            }
            Value::Return(inner) => self.native_text_call_tail(inner),
            _ => false,
        }
    }

    /// The root VAR an argument expression evaluates to — a bare `Var`, or the
    /// tail var of a value-`Block`/`Insert` (an inline composite construction
    /// `Pair{…}` lowers to a block whose last op is `Var(__ref_N)`).  Used by
    /// the `ViewOfLocalCall` classification to check whether the value backing a
    /// forward-borrowed param is a LOCAL built in this block.  `None` when the
    /// argument is not a simple var/composite (e.g. a literal or a call).
    pub(super) fn arg_root_var(arg: &Value) -> Option<u16> {
        match arg.unspan() {
            Value::Var(v) => Some(*v),
            Value::Block(bl) => bl.operators.last().and_then(Self::arg_root_var),
            Value::Insert(ops) => ops.last().and_then(Self::arg_root_var),
            Value::Return(inner) | Value::Drop(inner) => Self::arg_root_var(inner),
            _ => None,
        }
    }

    /// Peel `Span`/`Return` wrappers off an owned tail value, returning the inner
    /// call (spans dropped — codegen-irrelevant).  Used by the 2d bind to lift the
    /// call out of `return <call>` before rebinding it to `__tret`.
    pub(super) fn peel_to_inner_call(v: Value) -> Value {
        match v {
            Value::Span(b) => Self::peel_to_inner_call(b.1),
            Value::Return(inner) => Self::peel_to_inner_call(*inner),
            other => other,
        }
    }

    /// H12 — true when the returned expression **projects into** something the
    /// callee owns rather than *being* it: a field (`OpGetField`) or element
    /// (`OpGetVector`) read whose base spine reaches a non-argument LOCAL, or an
    /// inline CALL's temporary.
    ///
    /// That distinction is what makes a `Rename` delivery sound or not. Renaming the
    /// tail's work-ref onto the caller's return buffer delivers the value only when
    /// the tail IS that work-ref; when it merely points *inside* it, the record lives
    /// in a store the callee frees at scope exit, so it must be copied into the buffer
    /// first ([`materialize_view_return`](Self::materialize_view_return)).
    ///
    /// Replaces the narrower `return_field_base_is_call`, which saw only one corner of
    /// it — the field-off-a-call case (H9).  The element case had no predicate at all —
    /// `return b.cells[i]` and its implicit-tail twin both handed the caller a
    /// uniformly-null record, which a consumer reads as "absent" rather than
    /// "broken" (moros H12: an unwritten world cell and a dead one became
    /// indistinguishable).
    ///
    /// An ARGUMENT-rooted projection is deliberately excluded: the caller owns that
    /// store, so the view outlives the call and the dep-driven path already handles it.
    /// What a projection's BASE really is, seen through the wrappers a base arrives in.
    ///
    /// `container_dep` (loft#889) binds an inline call to a work-ref and leaves a block
    /// whose result is that ref, so the base of `make_bag().h[k]` is a Block where the
    /// walkers expect the `Var`.  Reading it as neither a var nor a call answered "this
    /// projection is rooted at nothing", and the field was delivered as if it owned what
    /// it points at.
    fn projection_base(v: &Value) -> &Value {
        match v.unspan() {
            Value::Block(bl) => bl.operators.last().map_or(v, Self::projection_base),
            Value::Insert(ops) => ops.last().map_or(v, Self::projection_base),
            other => other,
        }
    }

    /// `(H-Copy-Lease)` at a `return`: does the function hand out a COPY of a value of a type that
    /// declares `OpCopy` — a parameter, a member (`s.h`, `v[i]`, `t.0`), or a local that views
    /// one?  `(H-Move)` makes each of those a copy, and the lowering would hand the caller a view
    /// of the original instead, which takes no lease.  So the value is materialised into the
    /// return buffer, where the copy is a site the lease pass follows with the hook.  A local the
    /// function owns MOVES out and is not copied — a local promoted onto the buffer carries a dep
    /// without viewing anything, so the test is [`Self::var_views_an_argument`], not a dep list, and
    /// a local promoted onto the hidden return buffer is an argument by slot only
    /// ([`Self::is_hidden_param`]);
    /// a join is judged per arm at its own copies.
    pub(super) fn return_copies_a_leasing_value(&self, tail: &Value) -> bool {
        let leases = self
            .data
            .def(self.context)
            .returned()
            .base()
            .heap_def_nr()
            .is_some_and(|d| crate::lease::leases_whole(&self.data, d));
        if !leases {
            return false;
        }
        let (get_field, get_vector) = (
            self.data.def_nr("OpGetField"),
            self.data.def_nr("OpGetVector"),
        );
        match tail.unspan() {
            Value::Return(inner) => self.return_copies_a_leasing_value(inner),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|t| self.return_copies_a_leasing_value(t)),
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|t| self.return_copies_a_leasing_value(t)),
            Value::Var(v) => {
                *v < self.vars.count()
                    && !self.vars.is_compiler_generated(*v)
                    && ((self.vars.is_argument(*v) && !self.is_hidden_param(*v))
                        || self.var_views_an_argument(*v))
            }
            Value::TupleGet(..) => true,
            Value::Call(d, _) => *d == get_field || *d == get_vector,
            // A join copies on the arms that do; [`Self::materialize_view_return`] copies those
            // arms alone, so a fresh arm is handed up as the value it already is.
            Value::If(_, t, f) => {
                self.return_copies_a_leasing_value(t) || self.return_copies_a_leasing_value(f)
            }
            _ => false,
        }
    }

    /// Is the value a return hands out a JOIN — an `if` at its tail, through blocks?
    pub(super) fn return_tail_is_join(tail: &Value) -> bool {
        match tail.unspan() {
            Value::Return(inner) => Self::return_tail_is_join(inner),
            Value::Block(bl) => bl.operators.last().is_some_and(Self::return_tail_is_join),
            Value::Insert(ops) => ops.last().is_some_and(Self::return_tail_is_join),
            Value::If(..) => true,
            _ => false,
        }
    }

    /// loft#1977 — does the tail hand up the record a stored `reference<T>` names (an
    /// `OpGetDbRef` read, on any arm)?  That record's store belongs to whatever holds it, not
    /// to this frame or an argument, so `@FR-F-Ret`'s fresh value is a copy made here.
    pub(super) fn return_reads_a_stored_reference(&self, tail: &Value) -> bool {
        self.reads_a_stored_reference(tail, &mut Vec::new())
    }

    /// [`Self::return_reads_a_stored_reference`] with the variables a block of the tail bound
    /// to such a read: `h.link ?? S { … }` binds the read to its `__ncc` local and hands the
    /// local up on the arm where it is set (loft#2511).
    fn reads_a_stored_reference(&self, tail: &Value, bound: &mut Vec<u16>) -> bool {
        match tail.unspan() {
            Value::Return(inner) | Value::Drop(inner) => {
                self.reads_a_stored_reference(inner, bound)
            }
            Value::Block(bl) => self.ops_read_a_stored_reference(&bl.operators, bound),
            Value::Insert(ops) => self.ops_read_a_stored_reference(ops, bound),
            Value::If(_, t, f) => {
                self.reads_a_stored_reference(t, bound) || self.reads_a_stored_reference(f, bound)
            }
            // A place INSIDE the linked record reads that store as well (`g.b.defs[d]!`, the
            // element of a vector the link names): the same record whose home is the caller's
            // (`@FR-H-RefHome`), one projection further.  `LOFT_NO_LINKED_PLACE_COPY=1` copies
            // only the link's own read.
            Value::Call(d, args) => {
                // An item a cursor keeps (`peek(c)`, `@FR-I-Peek`) lies in a store of the
                // cursor's, which the caller's argument names no more than a link's record.
                *d == self.data.def_nr("OpGetDbRef")
                    || *d == self.data.def_nr("OpCursorPeek")
                    || (crate::use_analysis::names_a_place(&self.data, *d)
                        && !crate::env_once!(
                            std::env::var_os("LOFT_NO_LINKED_PLACE_COPY").is_some()
                        )
                        && args
                            .first()
                            .is_some_and(|base| self.reads_a_stored_reference(base, bound)))
            }
            // The other spelling of a projection: a tuple member of a variable bound to such a
            // read.
            Value::TupleGet(v, _) | Value::Var(v) => bound.contains(v),
            _ => false,
        }
    }

    fn ops_read_a_stored_reference(&self, ops: &[Value], bound: &mut Vec<u16>) -> bool {
        let Some((tail, before)) = ops.split_last() else {
            return false;
        };
        let mark = bound.len();
        for op in before {
            if let Value::Set(v, rhs) = op.unspan() {
                if self.reads_a_stored_reference(rhs, bound) {
                    bound.push(*v);
                } else {
                    bound.retain(|b| b != v);
                }
            }
        }
        let hit = self.reads_a_stored_reference(tail, bound);
        bound.truncate(mark.min(bound.len()));
        hit
    }

    pub(super) fn return_projects_into_local(&self, tail: &Value) -> bool {
        self.projects_into_local(tail, false)
    }

    /// [`Self::return_projects_into_local`], with `every_arm` asking the arms of a join
    /// whatever the return — the question the empty-dep leg of the selector asks, where no
    /// copy leg will copy the arms (loft#2289).
    pub(super) fn projects_into_local(&self, tail: &Value, every_arm: bool) -> bool {
        let (get_field, get_vector) = (
            self.data.def_nr("OpGetField"),
            self.data.def_nr("OpGetVector"),
        );
        match tail.unspan() {
            Value::Return(inner) | Value::Drop(inner) => self.projects_into_local(inner, every_arm),
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(|t| self.projects_into_local(t, every_arm)),
            Value::Insert(ops) => ops
                .last()
                .is_some_and(|t| self.projects_into_local(t, every_arm)),
            // An ARM of the tail is a tail too — `if take { t.l } else { null }` hands up
            // `t.l` on one path.  A function WITH a return buffer copies every arm into it
            // through `ref_return`'s copy leg, so only the buffer-less return (`-> S?`, a
            // nullable record has no buffer) asks here, and it materialises per arm
            // (@FR-F-Ret).
            // …and a NULLABLE return with a buffer (loft#1934): that copy leg does not peel
            // the `?` — copying a `null` arm into the buffer would answer a record — so its
            // arms are asked here as well and materialised per arm, a null arm left null.
            Value::If(_, t, f)
                if every_arm
                    || self.return_buffer().is_none()
                    || matches!(self.data.def(self.context).returned(), Type::Optional(_)) =>
            {
                self.projects_into_local(t, every_arm) || self.projects_into_local(f, every_arm)
            }
            // A TUPLE element read is a projection like the two op calls below, spelled as
            // a `Value` variant: it carries its base as a var NUMBER, so no call pattern
            // can see it. Rooted at a local, its store dies at scope exit like any other.
            Value::TupleGet(base, _) => !self.vars.is_argument(*base),
            Value::Call(d, args) if *d == get_field || *d == get_vector => {
                match args.first().map(Self::projection_base) {
                    // Rooted at a local: freed at scope exit, so the projection dangles.
                    Some(Value::Var(base)) => !self.vars.is_argument(*base),
                    // A field of a tuple element (`t.0.items`) roots at the tuple local.
                    Some(Value::TupleGet(base, _)) => !self.vars.is_argument(*base),
                    // A chained projection — recurse to find the root.
                    Some(inner @ Value::Call(bd, _)) if *bd == get_field || *bd == get_vector => {
                        self.return_projects_into_local(inner)
                    }
                    // A child record is read in its host's store (`is_projection_op`): an
                    // out-of-line field roots where its host does.
                    Some(Value::Call(bd, ba))
                        if ba.len() == 1 && self.data.def(*bd).name() == "OpRefFromChildRec" =>
                    {
                        self.return_projects_into_local(&ba[0])
                    }
                    // An inline call's result is an owned temporary (`__lift_N`), freed
                    // on the way out — the H9 case.
                    Some(Value::Call(_, _)) => true,
                    // `@FR-F-Ret` — a member of what a choice answers (`(may(k) ?? mk(7)).l`)
                    // lies in whichever record the arms hold.
                    Some(choice @ Value::If(..)) => self.choice_in_frame(choice),
                    _ => false,
                }
            }
            // `@FR-O-Move` — a call with no loft body that answers a view of its argument
            // (`json_parse(raw).item(1)`) reads a part of it as a projection does; on a
            // temporary the part's store ends with this frame.
            Value::Call(d, args) => self.views_a_temporary(*d, args),
            _ => false,
        }
    }

    /// Does an arm of `choice` answer a record this frame holds: a local that is no parameter, or
    /// a call's answer?  An absent arm holds none, so the read of a struct-enum's payload (its
    /// subject beside the null sentinel) is decided by the subject.
    fn choice_in_frame(&self, choice: &Value) -> bool {
        match Self::projection_base(choice) {
            Value::If(_, t, f) => self.choice_in_frame(t) || self.choice_in_frame(f),
            Value::Var(v) | Value::TupleGet(v, _) => !self.vars.is_argument(*v),
            Value::Call(d, _) if self.data.loft_defined(*d) => true,
            read @ Value::Call(..) => self.return_projects_into_local(read),
            _ => false,
        }
    }

    /// Is a call of `d` a view into a temporary: `d` has no loft body and its result borrows a
    /// parameter that `args` fills with the answer of a call this frame owns?
    /// `LOFT_NO_TEMP_PART_COPY=1` says no, and the view is answered as it stands (loft#3071).
    fn views_a_temporary(&self, d: u32, args: &[Value]) -> bool {
        let def = self.data.def(d);
        if self.data.loft_defined(d)
            || !def.returns_borrowed_view()
            || crate::env_once!(std::env::var_os("LOFT_NO_TEMP_PART_COPY").is_some())
        {
            return false;
        }
        let deps = def.returned().depend();
        deps.iter().any(|&a| {
            match args.get(a as usize).map(Self::projection_base) {
                Some(Value::Call(inner, inner_args)) => {
                    // A loft function's answer is lifted into a copy of this frame's own.
                    self.data.loft_defined(*inner)
                        || !self.data.def(*inner).returns_borrowed_view()
                        || self.views_a_temporary(*inner, inner_args)
                }
                _ => false,
            }
        })
    }

    /// Do the tail's bindings BORROW an argument's store?
    ///
    /// The `ls` twin of [`Self::return_views_a_caller_store`], and the one that fires for the
    /// filed shape: a `match` arm binds the element to `a` and the tail is then the bare `a`,
    /// so no projection is visible AT the tail and the fact lives in the binding's dep list
    /// instead.  `@FR-F-Ret` asks for a fresh value however the callee spelled the route to it.
    ///
    /// The mirror of [`Self::return_views_local`], which asks the same question about a LOCAL
    /// root and copies for the other reason — that one dangles, this one aliases.
    pub(super) fn return_views_an_argument(&self, ls: &[u16]) -> bool {
        // `&T` is `(F-Ret)`'s own exception: it exists to hand out a view, so materialising one
        // would BE the defect.  Through `base()`, which peels the `?` and not the `&` — the
        // question is about the route, and `@FR-N-Shape` asks only that `τ` and `τ?` answer
        // alike.
        if matches!(
            self.data.def(self.context).returned().base(),
            Type::RefVar(_)
        ) {
            return false;
        }
        ls.iter().any(|&v| self.var_views_an_argument(v))
    }

    /// Is every value `tail` may yield the answer of a function on a circle of calls?
    fn only_partners_answer(&self, tail: &Value) -> bool {
        let tail = match tail.unspan() {
            Value::Return(inner) => inner,
            _ => tail,
        };
        let mut arms = Vec::new();
        crate::closure_copy::arms(tail, &mut arms);
        arms.iter()
            .all(|a| matches!(a, Value::Call(d, _) if self.answering_circles.contains(d)))
    }

    /// Does this exit of a function on a circle of calls ([`Parser::answering_circles`]) answer a
    /// place of a parameter?  A call of a partner does not: the partner answers its own.
    pub(super) fn lends_on_a_circle(&self, ls: &[u16], l: &[Value]) -> bool {
        self.answering_circles.contains(&self.context)
            && l.last()
                .is_some_and(|tail| !self.only_partners_answer(tail))
            && ls.iter().any(|&v| {
                let visible = self
                    .data
                    .def(self.context)
                    .attributes()
                    .get(v as usize)
                    .is_some_and(|a| !a.hidden);
                (visible && self.vars.is_argument(v)) || self.var_views_an_argument(v)
            })
    }

    /// Every local the body passes as the hidden buffer of a call to a function the body
    /// sweep has not read yet.  Empty outside the body sweep.
    pub(super) fn unread_call_buffers(&self, body: &[Value]) -> std::collections::HashSet<u16> {
        let mut out = std::collections::HashSet::new();
        if !self.sweeping_bodies() {
            return out;
        }
        for op in body {
            op.any_node(&mut |n| {
                if let Value::Call(d, args) = n
                    && self.body_unread(*d)
                {
                    let def = self.data.def(*d);
                    for (a, attr) in def.attributes().iter().enumerate() {
                        if attr.hidden
                            && let Some(Value::Var(v)) = args.get(a).map(Value::unspan)
                        {
                            out.insert(*v);
                        }
                    }
                }
                false
            });
        }
        out
    }

    pub(super) fn site_value_ref(&self, tail: &Value) -> Option<u16> {
        match tail.unspan() {
            Value::Var(v) => Some(*v),
            Value::Return(inner) => self.site_value_ref(inner),
            Value::Block(bl) => bl.operators.last().and_then(|t| self.site_value_ref(t)),
            Value::Call(d, args) => {
                let def = self.data.def(*d);
                let i = def.attributes().iter().position(|a| {
                    a.hidden
                        && matches!(
                            &a.typedef,
                            Type::Reference(_, _) | Type::Vector(_, _) | Type::Enum(_, true, _)
                        )
                })?;
                match args.get(i).map(Value::unspan) {
                    Some(Value::Var(v)) => Some(*v),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// Rewrite a chained return site whose tail is a bare `call(..., w)`
    /// into the canonical NRVO pair `{ w = call(..., w); w }`.  A bare
    /// call tail only delivers its value via eval-stack-top — interp reads
    /// it, but scopes' `returned_var` sees no `Var`, so the fn epilogue
    /// emits `Return(Null)` and native returns the null sentinel.  The
    /// `Set` is a same-store self-assign at runtime (the call already
    /// wrote into `w`'s buffer — the no-op shape every consumer
    /// understands); a plain `{ call; w }` block would instead make the
    /// call a DISCARD whose result the witness machinery frees.
    /// @PLN85 — true iff a return tail's terminal value is a `match`/`if`,
    /// descending through `Insert`/`Block`/`Span`/`Return` wrappers.
    pub(super) fn tail_terminal_is_branch(v: &Value) -> bool {
        match v.unspan() {
            Value::If(_, _, _) => true,
            Value::Block(bl) => bl
                .operators
                .last()
                .is_some_and(Self::tail_terminal_is_branch),
            Value::Insert(ops) => ops.last().is_some_and(Self::tail_terminal_is_branch),
            Value::Return(inner) | Value::Drop(inner) => Self::tail_terminal_is_branch(inner),
            _ => false,
        }
    }
}
