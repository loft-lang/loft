// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! The scope check of the store records (`@PLN228`, STORE_RECORDS.md § The checks): every use
//! of a variable lies inside the variable's scope (`@FR-B-Scope`).
//!
//! A local's value ends with its scope: the scope's end releases it (`@FR-H-Drop`).  A pass that
//! homes a local in a narrower block than the one that reads it hands the reader a released
//! value, and the program answers wrong with nothing to report it at run time: in loft#2636 the
//! first arm's vector read back empty.  So this check reads the closed program's IR and reports
//! each use outside the variable's scope as a `store-out-of-scope` finding, beside the store
//! records' own kinds.
//!
//! Two forms outside the scope read no value, and are not uses: an initialisation to a constant
//! (a lift's entry `v = null`, which declares the variable for the frame) and a release (a block
//! whose value is a local is followed by that local's free, after the value's consumer).  The
//! live range a slot is placed by runs from the first write to the last mention whatever the
//! scopes say, so neither form costs a slot.
//!
//! A block whose last operator is a variable yields that variable as its value: the block's end
//! hands the value on instead of releasing it, so the variable is in scope wherever the block's
//! value is read after it (a `return` of a tuple a block built).
//!
//! For the same reason a variable that holds no store is not checked: an integer, a float, a
//! boolean, a character, a plain enum or a tuple of them.  Its scope's end releases nothing,
//! and its slot is live to its last mention, so a use after that end reads what the variable
//! holds.  Measured on loft#2636's shape with its fix reversed: the integer and text locals
//! answered right, the vector local answered empty.
//!
//! **The release of an unwritten local** (`unwritten_releases`, loft#2759).  A release reads the
//! slot it frees, so every path from the function's entry to it must have written the variable
//! first — its null-init, a bind, a lowering's write.  A path that never did hands the free the
//! frame's leftover bytes: the interpreter refuses a stack store (`BUG (#306)`), and a stale
//! reference there is freed outright (`@FR-H-Free`: release the store a reference NAMES).  The
//! walk is a must-write analysis over the IR's own control flow: an `if` keeps what both arms
//! wrote, a loop body's writes do not reach past the loop, a `return`/`break`/`continue` ends
//! its path.  Reported as `store-unwritten-free`.
//!
//! **Independence.**  The check reads only the IR's block nesting (`Block::scope`) and the
//! variable table's `scope`, never a predicate of `src/scopes/`, the pass whose result it
//! checks.  It runs under `LOFT_OWN_ORACLE=check-records`, the mode `scripts/own_sweep.py`
//! scores, and in the lifetime report (`LOFT_LIFETIME_CHECK`); it changes nothing it reads.

use crate::data::{Data, DefType, Type, Value};
use crate::variables::Function;

/// One use of a variable outside its scope.
pub struct Finding {
    pub var: u16,
    pub var_scope: u16,
    pub use_scope: u16,
    /// The source line of the statement holding the use (the IR's last `Line` marker), 0 when
    /// none precedes it.
    pub line: u32,
}

impl Finding {
    /// The one-line reason the report prints.
    #[must_use]
    pub fn reason(&self, vars: &Function) -> String {
        format!(
            "`{}` is used outside its scope: declared in scope {}, used in scope {}, after that \
             scope's end released its value",
            vars.name(self.var),
            self.var_scope,
            self.use_scope
        )
    }
}

/// Every use outside its scope in the closed program, `(definition, finding)`, in definition
/// order — for the one-report lifetime check (`crate::lifetime_check`).
pub fn findings(data: &Data) -> Vec<(u32, Finding)> {
    let releases = release_ops(data);
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if !matches!(def.def_type, DefType::Function)
            || matches!(def_body.code.unspan(), Value::Null)
        {
            continue;
        }
        out.extend(
            check_function(&def_body.variables, &def_body.code, &releases, data)
                .into_iter()
                .map(|f| (d, f)),
        );
    }
    out
}

/// Every release of an unwritten local in the closed program, `(definition, finding)` — for the
/// lifetime check (`crate::lifetime_check`).
pub fn unwritten_findings(data: &Data) -> Vec<(u32, Unwritten)> {
    let releases = release_ops(data);
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if !matches!(def.def_type, DefType::Function)
            || matches!(def_body.code.unspan(), Value::Null)
        {
            continue;
        }
        out.extend(
            unwritten_releases(&def_body.variables, &def_body.code, &releases)
                .into_iter()
                .map(|u| (d, u)),
        );
    }
    out
}

/// One release of a variable some path from the function's entry never wrote.
pub struct Unwritten {
    pub var: u16,
    /// The source line of the statement holding the release, 0 when none precedes it.
    pub line: u32,
}

impl Unwritten {
    /// The one-line reason the report prints.
    #[must_use]
    pub fn reason(&self, vars: &Function) -> String {
        format!(
            "`{}` is released where a path from the function's entry never wrote it: the free \
             reads the frame's leftover bytes",
            vars.name(self.var)
        )
    }
}

/// Every read of a local nothing in the closed program can have written by then,
/// `(definition, finding)` — for the lifetime check (`crate::lifetime_check`).
pub fn unwritten_read_findings(data: &Data) -> Vec<(u32, UnwrittenRead)> {
    let releases = release_ops(data);
    let mut out = Vec::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if !matches!(def.def_type, DefType::Function)
            || matches!(def_body.code.unspan(), Value::Null)
        {
            continue;
        }
        out.extend(
            unwritten_reads(&def_body.variables, &def_body.code, &releases)
                .into_iter()
                .map(|u| (d, u)),
        );
    }
    out
}

/// One read of a variable no path from the function's entry can have written by then.
pub struct UnwrittenRead {
    pub var: u16,
    /// The source line of the statement holding the read, 0 when none precedes it.
    pub line: u32,
}

impl UnwrittenRead {
    /// The one-line reason the report prints.
    #[must_use]
    pub fn reason(&self, vars: &Function) -> String {
        format!(
            "`{}` is read where nothing has written it yet: the read answers the frame's \
             leftover bytes",
            vars.name(self.var)
        )
    }
}

/// Every variable of `vars` that `code` reads in front of every write of it, first read each.
/// The walk takes a loop's first turn, where nothing its body writes further down is there yet,
/// and counts a write on any path as one, so each finding is a read of leftover bytes wherever
/// it is reached.
fn unwritten_reads(vars: &Function, code: &Value, releases: &[u32]) -> Vec<UnwrittenRead> {
    let mut walk = MayWrite {
        vars,
        releases,
        line: 0,
        written: vec![false; vars.count() as usize],
        found: Vec::new(),
    };
    walk.flow(code);
    walk.found
}

struct MayWrite<'a> {
    vars: &'a Function,
    releases: &'a [u32],
    line: u32,
    written: Vec<bool>,
    found: Vec<UnwrittenRead>,
}

impl MayWrite<'_> {
    fn write(&mut self, v: u16) {
        if let Some(w) = self.written.get_mut(v as usize) {
            *w = true;
        }
    }

    fn read(&mut self, v: u16) {
        if self.written.get(v as usize).copied().unwrap_or(true)
            || self.vars.is_argument(v)
            || holds_no_store(self.vars.tp(v))
            || self.vars.scope(v) == u16::MAX
            || self.found.iter().any(|u| u.var == v)
        {
            return;
        }
        self.found.push(UnwrittenRead {
            var: v,
            line: self.line,
        });
    }

    fn flow(&mut self, n: &Value) {
        match n {
            Value::Set(v, val) | Value::TuplePut(v, _, val) => {
                self.flow(val);
                self.write(*v);
            }
            // A release reads no value; [`unwritten_releases`] judges it.
            Value::Call(op, args) if self.releases.contains(op) => {
                for a in args {
                    if !matches!(a.unspan(), Value::Var(_) | Value::TupleGet(..)) {
                        self.flow(a);
                    }
                }
            }
            Value::Var(v) | Value::TupleGet(v, _) | Value::FnRefDnr(v) => self.read(*v),
            Value::CallRef(v, args) => {
                self.read(*v);
                for a in args {
                    self.flow(a);
                }
            }
            Value::Iter(v, source, next, body) => {
                self.flow(source);
                self.write(*v);
                self.flow(next);
                self.flow(body);
            }
            Value::Line(l) => self.line = *l,
            other => other.for_each_child(&mut |c| self.flow(c)),
        }
    }
}

/// Every variable of `vars` whose release in `code` some path reaches without a write of it
/// first, first release each.
fn unwritten_releases(vars: &Function, code: &Value, releases: &[u32]) -> Vec<Unwritten> {
    let mut walk = MustWrite {
        vars,
        releases,
        line: 0,
        found: Vec::new(),
    };
    let mut written = vec![false; vars.count() as usize];
    walk.flow(code, &mut written);
    walk.found
}

struct MustWrite<'a> {
    vars: &'a Function,
    releases: &'a [u32],
    line: u32,
    found: Vec<Unwritten>,
}

impl MustWrite<'_> {
    fn write(written: &mut [bool], v: u16) {
        if let Some(w) = written.get_mut(v as usize) {
            *w = true;
        }
    }

    /// A release of `v` here, after the writes in `written`.
    fn release(&mut self, v: u16, written: &[bool]) {
        if written.get(v as usize).copied().unwrap_or(true)
            || self.vars.is_argument(v)
            || holds_no_store(self.vars.tp(v))
            || self.vars.scope(v) == u16::MAX
            || self.found.iter().any(|u| u.var == v)
        {
            return;
        }
        self.found.push(Unwritten {
            var: v,
            line: self.line,
        });
    }

    fn all(&mut self, list: &[Value], written: &mut Vec<bool>) -> bool {
        for n in list {
            if !self.flow(n, written) {
                return false;
            }
        }
        true
    }

    /// Walk `n` with `written` the variables every path to it wrote; false when no path
    /// continues past it (a `return`, `break` or `continue` on every path).
    #[expect(
        clippy::too_many_lines,
        reason = "one walk whose arms share its state; a split would pass that state through every part"
    )]
    fn flow(&mut self, n: &Value, written: &mut Vec<bool>) -> bool {
        match n {
            Value::Set(v, val) | Value::TuplePut(v, _, val) => {
                let on = self.flow(val, written);
                Self::write(written, *v);
                on
            }
            // The FIRST operand is the one released; a later one is a witness the free compares
            // against (`OpFreeRefIfDistinct(placeholder, witness)`), which frees nothing of it.
            Value::Call(op, args) if self.releases.contains(op) => {
                for (i, a) in args.iter().enumerate() {
                    match a.unspan() {
                        Value::Var(v) | Value::TupleGet(v, _) if i == 0 => {
                            self.release(*v, written);
                        }
                        _ => {
                            if !self.flow(a, written) {
                                return false;
                            }
                        }
                    }
                }
                true
            }
            Value::Call(_, args) | Value::Insert(args) | Value::Tuple(args) => {
                self.all(args, written)
            }
            Value::Parallel(args) => {
                for a in args {
                    let mut arm = written.clone();
                    self.flow(a, &mut arm);
                }
                true
            }
            Value::CallRef(_, args) => self.all(args, written),
            Value::Block(bl) => self.all(&bl.operators, written),
            Value::Loop(bl) => {
                // The body may run any number of times: its writes reach its own later
                // operators, never the code after the loop, which a `break` reaches.
                let mut body = written.clone();
                self.all(&bl.operators, &mut body);
                true
            }
            Value::Iter(v, source, next, body) => {
                if !self.flow(source, written) {
                    return false;
                }
                let mut inner = written.clone();
                Self::write(&mut inner, *v);
                if self.flow(next, &mut inner) {
                    self.flow(body, &mut inner);
                }
                true
            }
            Value::If(c, t, e) => {
                if !self.flow(c, written) {
                    return false;
                }
                let mut wt = written.clone();
                let mut we = written.clone();
                let on_t = self.flow(t, &mut wt);
                let on_e = self.flow(e, &mut we);
                match (on_t, on_e) {
                    (true, true) => {
                        for (i, w) in written.iter_mut().enumerate() {
                            *w = wt[i] && we[i];
                        }
                        true
                    }
                    (true, false) => {
                        *written = wt;
                        true
                    }
                    (false, true) => {
                        *written = we;
                        true
                    }
                    (false, false) => false,
                }
            }
            Value::Return(v) => {
                self.flow(v, written);
                false
            }
            Value::Break(_) | Value::Continue(_) => false,
            Value::Drop(v) | Value::Yield(v) => self.flow(v, written),
            Value::Span(s) => self.flow(&s.1, written),
            Value::Line(l) => {
                self.line = *l;
                true
            }
            Value::Var(_)
            | Value::TupleGet(_, _)
            | Value::FnRefDnr(_)
            | Value::FnRef(_, _, _)
            | Value::Null
            | Value::Int(_)
            | Value::Enum(_, _)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Long(_)
            | Value::Single(_)
            | Value::Text(_)
            | Value::Keys(_)
            | Value::RawExpr(_) => true,
        }
    }
}

/// The `OpFree*` operators: a release of a variable reads no value of it.
fn release_ops(data: &Data) -> Vec<u32> {
    (0..data.definitions())
        .filter(|&d| data.def(d).name().starts_with("OpFree"))
        .collect()
}

/// The observer entry point, at the end of `close_program`.
pub fn observe(data: &Data) {
    let releases = release_ops(data);
    let Ok(mode) = std::env::var("LOFT_OWN_ORACLE") else {
        return;
    };
    if mode != "check-records" {
        return;
    }
    let mut reds = 0usize;
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if !matches!(def.def_type, DefType::Function)
            || matches!(def_body.code.unspan(), Value::Null)
        {
            continue;
        }
        for f in check_function(&def_body.variables, &def_body.code, &releases, data) {
            eprintln!(
                "RED {}: store-out-of-scope {} (v{}) of scope {} used in scope {} (@FR-B-Scope)",
                def.name(),
                def_body.variables.name(f.var),
                f.var,
                f.var_scope,
                f.use_scope
            );
            reds += 1;
        }
        for u in unwritten_releases(&def_body.variables, &def_body.code, &releases) {
            eprintln!(
                "RED {}: store-unwritten-free {} (v{}) released where a path never wrote it \
                 (line {}) (@FR-H-Free)",
                def.name(),
                def_body.variables.name(u.var),
                u.var,
                u.line
            );
            reds += 1;
        }
        for u in unwritten_reads(&def_body.variables, &def_body.code, &releases) {
            eprintln!(
                "RED {}: store-unwritten-read {} (v{}) read where nothing has written it yet \
                 (line {}) (@FR-H-Read)",
                def.name(),
                def_body.variables.name(u.var),
                u.var,
                u.line
            );
            reds += 1;
        }
    }
    eprintln!("SCOPE-CHECK: {reds} RED finding(s)");
}

/// Every variable of `vars` that `code` uses outside the variable's scope, first use each.
fn check_function(vars: &Function, code: &Value, releases: &[u32], data: &Data) -> Vec<Finding> {
    // Scope 0 is the function's own: the body block opens scope 1 inside it.
    let mut walk = Walk {
        vars,
        releases,
        data,
        yielded: Vec::new(),
        line: 0,
        open: vec![0],
        found: Vec::new(),
    };
    walk.node(code);
    walk.found
}

struct Walk<'a> {
    vars: &'a Function,
    /// The `OpFree*` operators: a release of a variable reads no value of it.
    releases: &'a [u32],
    data: &'a Data,
    /// The variables a block yielded as its value: they outlive that block.
    yielded: Vec<u16>,
    /// The source line of the statement being read.
    line: u32,
    /// The scopes enclosing the node being read, outermost first: the function's own (0), then
    /// one per enclosing block.
    open: Vec<u16>,
    found: Vec<Finding>,
}

impl Walk<'_> {
    /// A use of variable `v` here.  An argument lives for the whole call; a variable whose
    /// scope was never set (`u16::MAX`) was never placed, so it has no slot to lose.
    fn use_of(&mut self, v: u16) {
        if self.vars.is_argument(v) || holds_no_store(self.vars.tp(v)) || self.yielded.contains(&v)
        {
            return;
        }
        let s = self.vars.scope(v);
        if s == u16::MAX || self.open.contains(&s) || self.found.iter().any(|f| f.var == v) {
            return;
        }
        self.found.push(Finding {
            var: v,
            var_scope: s,
            use_scope: self.open.last().copied().unwrap_or(u16::MAX),
            line: self.line,
        });
    }

    /// A constant written to a variable — a literal, a typed null (`OpConv*FromNull()`) or a
    /// tuple of them —
    /// is an initialisation: it reads no value, so a sibling scope can disturb nothing.
    fn is_constant(&self, val: &Value) -> bool {
        match val.unspan() {
            Value::Null
            | Value::Int(_)
            | Value::Enum(_, _)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Long(_)
            | Value::Single(_)
            | Value::Text(_) => true,
            Value::Tuple(items) => items.iter().all(|i| self.is_constant(i)),
            Value::Call(op, args) => {
                let name = self.data.def(*op).name();
                args.is_empty() && name.starts_with("OpConv") && name.ends_with("FromNull")
            }
            _ => false,
        }
    }

    fn all(&mut self, list: &[Value]) {
        for n in list {
            self.node(n);
        }
    }

    /// Every form that names a variable counts as its use, not only `Var`: `Set`, `Iter`,
    /// `TupleGet`, `TuplePut`, `CallRef`, `FnRef` and `FnRefDnr` carry the number outside a
    /// `Var` node.  The forms with no arm here carry no variable number and no child node.
    fn node(&mut self, n: &Value) {
        match n {
            Value::Var(v) | Value::TupleGet(v, _) | Value::FnRefDnr(v) | Value::FnRef(_, v, _) => {
                self.use_of(*v);
            }
            Value::Set(v, val) => {
                self.node(val);
                if !self.is_constant(val) {
                    self.use_of(*v);
                }
            }
            Value::TuplePut(v, _, val) => {
                self.node(val);
                self.use_of(*v);
            }
            Value::Call(op, args)
                if self.releases.contains(op)
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(_))) =>
            {
                self.all(&args[1..]);
            }
            Value::CallRef(v, args) => {
                self.use_of(*v);
                self.all(args);
            }
            Value::Iter(v, source, next, body) => {
                self.use_of(*v);
                self.node(source);
                self.node(next);
                self.node(body);
            }
            Value::Block(bl) | Value::Loop(bl) => {
                self.open.push(bl.scope);
                self.all(&bl.operators);
                self.open.pop();
                if let Some(Value::Var(w)) = bl.operators.last().map(Value::unspan) {
                    self.yielded.push(*w);
                }
            }
            Value::If(c, t, e) => {
                self.node(c);
                // A pattern binds its names in the condition — a guard, a repetition's test —
                // and the arm reads them: the condition's blocks stay open in the THEN branch,
                // the arm the pattern binds into (`(B-Scope)`: a match arm's pattern binds into
                // its guard and its body).
                let mut cond = Vec::new();
                yield_scopes(c, &mut cond);
                let depth = self.open.len();
                self.open.extend(cond);
                self.node(t);
                self.open.truncate(depth);
                self.node(e);
            }
            Value::Call(_, args)
            | Value::Insert(args)
            | Value::Tuple(args)
            | Value::Parallel(args) => self.all(args),
            Value::Return(v) | Value::Drop(v) | Value::Yield(v) => self.node(v),
            Value::Span(s) => self.node(&s.1),
            Value::Line(l) => self.line = *l,
            Value::Null
            | Value::Int(_)
            | Value::Enum(_, _)
            | Value::Boolean(_)
            | Value::Float(_)
            | Value::Long(_)
            | Value::Single(_)
            | Value::Text(_)
            | Value::Break(_)
            | Value::Continue(_)
            | Value::Keys(_)
            | Value::RawExpr(_) => {}
        }
    }
}

/// A type whose value has no store, so a scope's end releases nothing of it.
fn holds_no_store(tp: &Type) -> bool {
    // `.base()`: a `τ?` is `τ`'s storage behind a nullability marker (`@FR-N-Shape`).
    match tp.base() {
        Type::Integer(_)
        | Type::Boolean
        | Type::Float
        | Type::Single
        | Type::Character
        | Type::Enum(_, false, _) => true,
        Type::Tuple(items) => items.iter().all(holds_no_store),
        _ => false,
    }
}

/// The scopes of the blocks `n` yields its value through: a block and its last operator, an
/// `if`'s two branches.  A variable these blocks bind is the condition's binding.
fn yield_scopes(n: &Value, out: &mut Vec<u16>) {
    match n.unspan() {
        Value::Block(bl) => {
            out.push(bl.scope);
            if let Some(last) = bl.operators.last() {
                yield_scopes(last, out);
            }
        }
        Value::If(_, t, e) => {
            yield_scopes(t, out);
            yield_scopes(e, out);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::check_function;
    use crate::data::{Block, Data, Deps, I32, Type, Value};
    use crate::variables::Function;

    /// The definition number the tests use for a release (`OpFree*`).
    const FREE: u32 = 7;

    fn vec_tp() -> Type {
        Type::Vector(Box::new(I32.clone()), Deps::none())
    }

    fn block(scope: u16, operators: Vec<Value>) -> Value {
        Value::Block(Box::new(Block {
            name: "test",
            operators,
            result: Type::Void,
            scope,
            var_size: 0,
        }))
    }

    fn free(v: u16) -> Value {
        Value::Call(FREE, vec![Value::Var(v)])
    }

    fn check(f: &Function, code: &Value) -> Vec<(u16, u16, u16)> {
        check_function(f, code, &[FREE], &Data::new())
            .iter()
            .map(|x| (x.var, x.var_scope, x.use_scope))
            .collect()
    }

    fn unwritten(f: &Function, code: &Value) -> Vec<u16> {
        super::unwritten_releases(f, code, &[FREE])
            .iter()
            .map(|u| u.var)
            .collect()
    }

    /// loft#2759's shape: `o` lifted to the function's scope, its null-init placed inside the
    /// `else` of the first `if`, its release at the function's end — the first arm reaches the
    /// release with the slot unwritten.
    #[test]
    fn a_release_some_path_reaches_unwritten_is_reported() {
        let mut f = Function::new("n_t", "t.loft");
        let o = f.add_unique("o", &vec_tp(), 1);
        let code = block(
            1,
            vec![
                Value::If(
                    Box::new(Value::Boolean(true)),
                    Box::new(block(2, vec![])),
                    Box::new(Value::Insert(vec![
                        Value::Set(o, Box::new(Value::Null)),
                        Value::If(
                            Box::new(Value::Boolean(true)),
                            Box::new(block(3, vec![Value::Set(o, Box::new(Value::Var(o)))])),
                            Box::new(block(4, vec![Value::Set(o, Box::new(Value::Var(o)))])),
                        ),
                    ])),
                ),
                free(o),
            ],
        );
        assert_eq!(unwritten(&f, &code), vec![o]);
    }

    /// The forms that are not reported: a write ahead of the `if`, a write in both arms, an arm
    /// that returns instead, and a loop whose body writes and releases on each pass.
    #[test]
    #[expect(
        clippy::many_single_char_names,
        reason = "IR walk in the plan's notation: f holder, g closure, o owner, c capture, v value"
    )]
    fn releases_every_path_reaches_written_are_not_reported() {
        let mut f = Function::new("n_t", "t.loft");
        let a = f.add_unique("a", &vec_tp(), 1);
        let b = f.add_unique("b", &vec_tp(), 1);
        let c = f.add_unique("c", &vec_tp(), 1);
        let l = f.add_unique("l", &vec_tp(), 5);
        let set = |v: u16| Value::Set(v, Box::new(Value::Null));
        let code = block(
            1,
            vec![
                set(a),
                Value::If(
                    Box::new(Value::Boolean(true)),
                    Box::new(block(2, vec![set(b)])),
                    Box::new(block(3, vec![set(b)])),
                ),
                Value::If(
                    Box::new(Value::Boolean(true)),
                    Box::new(block(4, vec![set(c)])),
                    Box::new(Value::Return(Box::new(Value::Null))),
                ),
                Value::Loop(Box::new(Block {
                    name: "test",
                    operators: vec![set(l), free(l), Value::Break(0)],
                    result: Type::Void,
                    scope: 5,
                    var_size: 0,
                })),
                free(a),
                free(b),
                free(c),
            ],
        );
        assert_eq!(unwritten(&f, &code), Vec::<u16>::new());
    }

    /// loft#2636's shape: `v` homed in the `if`'s first arm (scope 2) and released at its end,
    /// then read after the `if` in the body (scope 1).
    #[test]
    fn a_local_homed_in_an_arm_and_read_after_it_is_reported() {
        let mut f = Function::new("n_t", "t.loft");
        let v = f.add_unique("v", &vec_tp(), 2);
        let code = block(
            1,
            vec![
                Value::If(
                    Box::new(Value::Boolean(true)),
                    Box::new(block(
                        2,
                        vec![Value::Set(v, Box::new(Value::Var(v))), free(v)],
                    )),
                    Box::new(block(3, vec![])),
                ),
                Value::Return(Box::new(Value::Var(v))),
            ],
        );
        assert_eq!(check(&f, &code), vec![(v, 2, 1)]);
    }

    /// The forms that are not reported: a local of the enclosing block read in a nested one, a
    /// function-level local (scope 0), an initialisation to a constant and a release outside the
    /// scope, a pattern's binder read in the THEN branch of the `if` whose condition bound it,
    /// and a variable that holds no store.
    #[test]
    fn uses_the_rule_allows_are_not_reported() {
        let mut f = Function::new("n_t", "t.loft");
        let outer = f.add_unique("o", &vec_tp(), 1);
        let top = f.add_unique("t", &vec_tp(), 0);
        let late = f.add_unique("l", &vec_tp(), 3);
        let bound = f.add_unique("b", &vec_tp(), 4);
        let kept = f.add_unique("k", &I32, 5);
        let code = block(
            1,
            vec![
                Value::Set(late, Box::new(Value::Null)),
                Value::Set(outer, Box::new(Value::Var(top))),
                block(2, vec![Value::Var(outer), Value::Var(top)]),
                block(3, vec![Value::Set(late, Box::new(Value::Var(top)))]),
                free(late),
                Value::If(
                    Box::new(block(4, vec![Value::Set(bound, Box::new(Value::Var(top)))])),
                    Box::new(Value::Var(bound)),
                    Box::new(Value::Null),
                ),
                block(5, vec![Value::Set(kept, Box::new(Value::Var(top)))]),
                Value::Var(kept),
                free(outer),
                free(top),
                free(bound),
            ],
        );
        assert_eq!(check(&f, &code), vec![]);
    }

    /// A use spelled outside a `Var` node is a use: a tuple read out of scope is reported.
    #[test]
    fn a_tuple_read_out_of_scope_is_reported() {
        let mut f = Function::new("n_t", "t.loft");
        let v = f.add_unique("v", &vec_tp(), 2);
        let code = block(1, vec![block(2, vec![free(v)]), Value::TupleGet(v, 0)]);
        assert_eq!(check(&f, &code), vec![(v, 2, 1)]);
    }

    /// A block that yields its variable hands it on: a `return` of it after the block reads
    /// the block's value, not a released one.
    #[test]
    fn a_block_s_yielded_variable_outlives_the_block() {
        let mut f = Function::new("n_t", "t.loft");
        let w = f.add_unique("w", &vec_tp(), 2);
        let code = block(
            1,
            vec![
                block(2, vec![Value::Set(w, Box::new(Value::Null)), Value::Var(w)]),
                Value::Return(Box::new(Value::Var(w))),
            ],
        );
        assert_eq!(check(&f, &code), vec![]);
    }

    /// The binder of an `if`'s condition is not in scope in its ELSE branch.
    #[test]
    fn a_condition_binder_read_in_the_else_branch_is_reported() {
        let mut f = Function::new("n_t", "t.loft");
        let v = f.add_unique("v", &vec_tp(), 2);
        let code = block(
            1,
            vec![Value::If(
                Box::new(block(
                    2,
                    vec![Value::Set(v, Box::new(Value::Null)), free(v)],
                )),
                Box::new(Value::Null),
                Box::new(Value::Var(v)),
            )],
        );
        assert_eq!(check(&f, &code), vec![(v, 2, 1)]);
    }
}
