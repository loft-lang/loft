// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)
//! `(R-ReturnField)` — the returned FIELD of an owned local is answered as the local's own
//! store at the field's position.  Enforces `@FR-R-ReturnField`.
//!
//! The decoder shape: `d = decode(bytes); return d.value` (or `v = d.value; return v`).  The
//! parser materialises such an exit — the return buffer is minted, the field deep-copied into
//! it, the local freed (`materialized_view_return`) — because a view of a frame local would
//! dangle once the frame's free ran.  When the local is the frame's OWN store and this exit is
//! the last thing that names it, the copy buys nothing: the store is handed to the caller as
//! it stands, the handle pointing at the field, and the caller releases it whole exactly as it
//! releases any adopted store (a store's free is keyed on the store, never on the handle's
//! type or position).
//!
//! Admission, per exit block: the block is the parser's `materialized_view_return` over the
//! function's own return buffer; the copy's source is a field path rooted at a LOCAL that is
//! not a parameter, not a hidden buffer, and owned (dep-empty) — or a local VIEW of such a root
//! (`v = d.value`); the returned record type owns heap (a scalar-only record is the native
//! value form's to answer, and its copy is a few words); the block frees the root; and every
//! other statement between the copy and the return is a store free or a text free.  The
//! rewrite drops the buffer's mint, the copy and the root's own free, returns the source, and
//! re-witnesses every other store free against the ROOT — a buffer that aliases the handed
//! store (a pooled `__ref_N` the root adopted, r12; an alias `q = p`, r5) is then skipped, and
//! one that does not is freed as before.  Declines keep the copy: any other statement in the
//! block, a root that is a parameter or a view, a source that is not a field path, a
//! return buffer that is not the function's own.  The exit reaches this pass in one of two
//! spellings — the bare block, or the copy under a PRESENCE TEST of its source with the frees
//! after it (`Cx::tested_exit`) — and one admission decides both.  `LOFT_NO_RETURN_FIELD=1` is the switch;
//! `LOFT_TRACE_PLACE=1` names each admission and decline.  Both backends: decided in the
//! scope pass on the settled IR, after the exit vector it may compose with.
use crate::data::{Block, Data, Deps, Type, Value};
use crate::database::Stores;
use crate::fxhash::FxHashMap as HashMap;
use crate::variables::Function;

/// The block a rewritten exit becomes: a hand-over, which no reader of the materialised
/// block's shape (the native value form, the copy census) should take for a copy.
pub const HANDOVER: &str = "return_field_handover";

struct Ops {
    database: u32,
    copy: u32,
    get_field: u32,
    free_ref: u32,
    free_if_distinct: u32,
    free_text: u32,
    is_null: u32,
    null_sentinel: u32,
    distinct_store: u32,
}

impl Ops {
    fn lookup(data: &Data) -> Option<Self> {
        let nr = |n: &str| {
            let d = data.def_nr(n);
            (d != u32::MAX).then_some(d)
        };
        Some(Self {
            database: nr("OpDatabase")?,
            copy: nr("OpCopyRecord")?,
            get_field: nr("OpGetField")?,
            free_ref: nr("OpFreeRef")?,
            free_if_distinct: nr("OpFreeRefIfDistinct")?,
            free_text: nr("OpFreeText")?,
            is_null: nr("OpRefIsNull")?,
            null_sentinel: nr("OpNullRefSentinel")?,
            distinct_store: nr("OpDistinctStore")?,
        })
    }
}

pub fn rewrite(data: &mut Data, database: &Stores, d_nr: u32) {
    if !crate::keys::return_field_enabled() {
        return;
    }
    let Some(ops) = Ops::lookup(data) else {
        return;
    };
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !def.is_loft_defined(def_body) {
        return;
    }
    let Some(rb) = own_return_buffer(data, d_nr) else {
        return;
    };
    // Only a materialised exit is rewritten, bare or under its presence test; a body with none
    // pays for no walk and no bind table.
    if !def_body
        .code
        .any_node(&mut |n| matches!(n, Value::Block(bl) if bl.name == "materialized_view_return"))
    {
        return;
    }
    let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let binds = field_binds(&ops, &code);
    let mut cx = Cx {
        data,
        database,
        function: def_body.variables(),
        ops: &ops,
        rb,
        name: def.name(),
        fired: 0,
        binds,
    };
    cx.walk(&mut code);
    let fired = cx.fired;
    data.bodies[d_nr as usize].code = code;
    if fired > 0 {
        crate::rewrite_census::fired("R-ReturnField", fired);
    }
}

fn own_return_buffer(data: &Data, d_nr: u32) -> Option<u16> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let idx = def.hidden_return_buffer_attr()?;
    let name = def.attributes().get(idx)?.var_name();
    let v = def_body.variables().var(name);
    (v != u16::MAX && def_body.variables().is_argument(v)).then_some(v)
}

struct Cx<'a> {
    data: &'a Data,
    database: &'a Stores,
    function: &'a Function,
    ops: &'a Ops,
    rb: u16,
    name: &'a str,
    fired: usize,
    /// Per local, the root of each value bound to it when that value is a field path, and
    /// `None` for a bind that is not one.  A local's dep list is one fact for all its binds
    /// and may name a store only SOME of them view (a `??` binding names its subject, not
    /// its default), so a local view is admitted on its binds, every one of them.
    binds: HashMap<u16, Vec<Option<u16>>>,
}

/// The root local of a field path — `OpGetField(… OpGetField(Var(root), _, _) …, _, _)`.
fn field_path_root(ops: &Ops, v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Call(d, args) if *d == ops.get_field && args.len() == 3 => match args[0].unspan() {
            Value::Var(root) => Some(*root),
            inner => field_path_root(ops, inner),
        },
        _ => None,
    }
}

/// Every bind of each local in `code`, read as the root of the field path it binds (`None` for
/// a bind that is not a field path).
fn field_binds(ops: &Ops, code: &Value) -> HashMap<u16, Vec<Option<u16>>> {
    let mut binds: HashMap<u16, Vec<Option<u16>>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(v, val) = n.unspan() {
            binds.entry(*v).or_default().push(field_path_root(ops, val));
        }
    });
    binds
}

/// The root local the copy's source reads a field of: the root of a field path, or of the one
/// local a source local views when every bind of it is a field of that root (`v = d.value`).
fn source_root(
    ops: &Ops,
    function: &Function,
    binds: &HashMap<u16, Vec<Option<u16>>>,
    src: &Value,
) -> Result<u16, &'static str> {
    if let Some(root) = field_path_root(ops, src) {
        return Ok(root);
    }
    let Value::Var(v) = src.unspan() else {
        return Err("the copy's source is not a field path or a local");
    };
    if function.is_argument(*v) {
        return Err("the source is a parameter");
    }
    let deps = function.tp(*v).depend();
    if deps.len() != 1 || deps[0] >= function.count() {
        return Err("the source local does not view one local");
    }
    if !binds
        .get(v)
        .is_some_and(|b| b.iter().all(|r| *r == Some(deps[0])))
    {
        return Err("a bind of the source local is not a field of its root");
    }
    Ok(deps[0])
}

/// Is `root` a record local this frame owns outright: not a parameter or a hidden buffer, freed
/// here, present, and viewing nothing?
fn owned_local(function: &Function, rb: u16, root: u16) -> Result<(), &'static str> {
    if function.is_argument(root) {
        return Err("the root is a parameter");
    }
    if function.is_caller_hidden_buf(root) || root == rb {
        return Err("the root is a hidden buffer");
    }
    if function.is_skip_free(root) {
        return Err("the root is never freed here");
    }
    // `@FR-N-Shape` — read the nullability marker rather than fall through a missing arm.
    let (shape, nullable) = function.tp(root).peel_optional();
    if nullable {
        return Err("the root is nullable");
    }
    match shape {
        Type::Reference(_, deps) | Type::Enum(_, true, deps) if deps.is_empty() => Ok(()),
        _ => Err("the root is not an owned record local"),
    }
}

/// `@FR-R-ReturnField` — may this pass take the materialised exit `bl` of function `d_nr`?
/// Asked by the scope pass before it rewrites a return join one of whose arms is such an exit
/// (`Scopes::join_released_per_arm`): it answers the SOURCE half of [`Cx::admit`] — the copy
/// reads a field of a record local this frame owns — which the exit already has there.  The
/// frees the other half reads are the scope pass's own, placed after it asks.  `false` means
/// this pass never takes the exit, so the join is the scope pass's to release per arm; `true`
/// where it may, and the join keeps the form this pass reads.  A body this pass skips
/// altogether (the switch off, no own buffer) answers `false`.
pub(crate) fn may_take(data: &Data, function: &Function, d_nr: u32, bl: &Block) -> bool {
    if !crate::keys::return_field_enabled() || bl.name != "materialized_view_return" {
        return false;
    }
    let Some(ops) = Ops::lookup(data) else {
        return false;
    };
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    if !def.is_loft_defined(def_body) {
        return false;
    }
    let Some(rb) = own_return_buffer(data, d_nr) else {
        return false;
    };
    let Some(src) = bl.operators.iter().find_map(|op| match op.unspan() {
        Value::Call(d, args) if *d == ops.copy && args.len() == 3 => Some(&args[0]),
        _ => None,
    }) else {
        return false;
    };
    let binds = field_binds(&ops, &def_body.code);
    source_root(&ops, function, &binds, src)
        .is_ok_and(|root| owned_local(function, rb, root).is_ok())
}

/// What the copy's source is: the field path's root local, and the source expression the
/// exit will answer instead of the buffer.
struct Source {
    root: u16,
}

impl Cx<'_> {
    fn walk(&mut self, node: &mut Value) {
        if let Value::Block(bl) = node.unspan_mut()
            && bl.name == "materialized_view_return"
        {
            match self.admit(bl) {
                Ok(src) => {
                    self.fired += 1;
                    if crate::keys::trace_place() {
                        eprintln!(
                            "[return-field] fn={} root={}: ADMITTED",
                            self.name,
                            self.function.name(src.root)
                        );
                    }
                    self.apply(bl, &src);
                    return;
                }
                Err(why) => {
                    crate::rewrite_census::declined_in(
                        "R-ReturnField",
                        self.name,
                        &bl.scope.to_string(),
                        why,
                    );
                    if crate::keys::trace_place() {
                        eprintln!("[return-field] fn={}: DECLINED — {why}", self.name);
                    }
                }
            }
        }
        if let Value::Block(bl) = node.unspan_mut()
            && let Some((at, mut exit)) = self.tested_exit(&bl.operators)
        {
            match self.admit(&exit) {
                Ok(src) => {
                    self.fired += 1;
                    if crate::keys::trace_place() {
                        eprintln!(
                            "[return-field] fn={} root={}: ADMITTED (presence-tested)",
                            self.name,
                            self.function.name(src.root)
                        );
                    }
                    self.apply(&mut exit, &src);
                    bl.operators.truncate(at);
                    bl.operators.push(Value::Block(Box::new(exit)));
                }
                Err(why) => {
                    if crate::rewrite_census::declines_wanted() {
                        let site = format!("{}:tested {}", self.name, bl.scope);
                        crate::rewrite_census::declined("R-ReturnField", &site, why);
                    }
                    if crate::keys::trace_place() {
                        eprintln!(
                            "[return-field] fn={}: DECLINED (presence-tested) — {why}",
                            self.name
                        );
                    }
                }
            }
        }
        node.for_each_child_mut(&mut |c| self.walk(c));
    }

    /// The exit in its PRESENCE-TESTED spelling, rebuilt as the bare exit block
    /// [`Self::admit`] reads.  A return copy of a source that may be absent (`@FR-N-Store`: a
    /// field of an owned record a null has reached) is
    ///
    /// ```text
    /// ret = if OpRefIsNull(src) null else { mint; …; copy(src, rb); rb };
    /// frees…;
    /// return ret;
    /// ```
    ///
    /// where the bare one is `{ mint; …; copy(src, rb); frees…; return rb }`.  The two differ
    /// by the test and by where the frees stand, so the same admission decides both, and the
    /// hand-over answers the test by itself: a field of a null root is null.  The release of
    /// the function's own buffer that guards the mint (`if OpDistinctStore(rb, _) …`) goes
    /// with the mint the rewrite removes.  `None` for any other statement list, which keeps
    /// the tested copy.
    fn tested_exit(&self, ops: &[Value]) -> Option<(usize, Block)> {
        let (last, before) = ops.split_last()?;
        let Value::Return(r) = last.unspan() else {
            return None;
        };
        let Value::Var(ret) = r.unspan() else {
            return None;
        };
        let at = before.iter().rposition(
            |op| matches!(op.unspan(), Value::Set(v, val) if v == ret && self.tested_copy(val).is_some()),
        )?;
        let Value::Set(_, val) = before[at].unspan() else {
            return None;
        };
        let copy = self.tested_copy(val)?;
        let (tail, head) = copy.operators.split_last()?;
        if !matches!(tail.unspan(), Value::Var(b) if *b == self.rb) {
            return None;
        }
        let mut operators = head.to_vec();
        operators.extend(
            before[at + 1..]
                .iter()
                .filter(|op| !self.guards_own_buffer(op))
                .map(|op| self.keyed_on_buffer(op, *ret)),
        );
        operators.push(Value::Return(Box::new(Value::Var(self.rb))));
        let mut exit = copy.clone();
        exit.operators = operators;
        Some((at, exit))
    }

    /// A free after the tested copy, as the bare exit spells it: keyed on the buffer, where the
    /// tested one keys it on the answer `ret`, whose bind goes with the copy.
    fn keyed_on_buffer(&self, op: &Value, ret: u16) -> Value {
        let mut op = op.clone();
        if let Value::Call(d, args) = op.unspan_mut()
            && *d == self.ops.free_if_distinct
            && args.len() == 2
            && matches!(args[1].unspan(), Value::Var(w) if *w == ret)
        {
            args[1] = Value::Var(self.rb);
        }
        op
    }

    /// `if OpRefIsNull(src) null else { …; copy(src, rb); rb }` — the copy block, when the
    /// test asks the very source the copy reads.
    fn tested_copy<'v>(&self, val: &'v Value) -> Option<&'v Block> {
        let Value::If(cond, absent, copy) = val.unspan() else {
            return None;
        };
        let Value::Call(d, tested) = cond.unspan() else {
            return None;
        };
        let null = matches!(absent.unspan(), Value::Call(n, a)
            if *n == self.ops.null_sentinel && a.is_empty());
        let Value::Block(bl) = copy.unspan() else {
            return None;
        };
        if *d != self.ops.is_null || tested.len() != 1 || !null {
            return None;
        }
        if bl.name != "materialized_view_return" {
            return None;
        }
        let reads_tested = bl.operators.iter().any(|op| {
            matches!(op.unspan(), Value::Call(c, args)
                if *c == self.ops.copy
                    && args.len() == 3
                    && args[0].unspan() == tested[0].unspan())
        });
        reads_tested.then_some(bl)
    }

    /// The release of the function's own buffer where the exit minted one it does not
    /// answer: `if OpDistinctStore(rb, <the buffer as it arrived>) OpFreeRefIfDistinct(rb, ret)`.
    fn guards_own_buffer(&self, op: &Value) -> bool {
        let Value::If(cond, free, _) = op.unspan() else {
            return false;
        };
        let own = |v: &Value| matches!(v.unspan(), Value::Var(b) if *b == self.rb);
        matches!(cond.unspan(), Value::Call(d, args)
            if *d == self.ops.distinct_store && args.first().is_some_and(own))
            && matches!(free.unspan(), Value::Call(d, args)
                if *d == self.ops.free_if_distinct && args.first().is_some_and(own))
    }

    /// The source's root: a field path's root, or a local whose every bind is a field path of
    /// one root — the local's ONE dep.
    fn source_root(&self, src: &Value) -> Result<u16, &'static str> {
        source_root(self.ops, self.function, &self.binds, src)
    }

    fn owned_local(&self, root: u16) -> Result<(), &'static str> {
        owned_local(self.function, self.rb, root)
    }

    fn free_subject(&self, op: &Value) -> Option<u16> {
        match op.unspan() {
            Value::Call(d, args)
                if (*d == self.ops.free_ref || *d == self.ops.free_if_distinct)
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(_))) =>
            {
                match args[0].unspan() {
                    Value::Var(x) => Some(*x),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// The witness of a guarded free that stays its witness when the root is handed over: a
    /// local's own call buffer, which the same exit releases after it.  The two may be one
    /// store, and only this pair says so — keyed on the root, each would release it
    /// (`@FR-O-Complete`).  The buffer's release is keyed on the root, so the pair declines
    /// where the buffer is the store handed out.
    fn released_after(&self, op: &Value, later: &[Value], root: u16) -> Option<u16> {
        let Value::Call(d, args) = op.unspan() else {
            return None;
        };
        let [_, w] = args.as_slice() else {
            return None;
        };
        match w.unspan() {
            Value::Var(w)
                if *d == self.ops.free_if_distinct
                    && *w != root
                    && *w != self.rb
                    && later.iter().any(|l| self.free_subject(l) == Some(*w)) =>
            {
                Some(*w)
            }
            _ => None,
        }
    }

    /// A statement that may stand between the buffer's mint and the copy: a bind (a lifted
    /// root's, r10), or the lazy mint-or-release of the HIDDEN buffer a lifted call is handed
    /// (`@FR-O-LazyBuffer`, `if OpRefIsNull(b) { mint b } else { release b }`).  Neither names
    /// the function's own buffer or reads the root, so the copy's source and the frees after it
    /// are what they are without them; the natural spelling `return f(x).k` puts the guard here,
    /// where `d = f(x); return d.k` leaves it outside the block.
    fn before_copy(&self, op: &Value) -> bool {
        match op.unspan() {
            Value::Set(_, _) => true,
            Value::If(cond, _, _) => matches!(cond.unspan(), Value::Call(d, args)
                if *d == self.ops.is_null
                    && matches!(args.as_slice(), [b] if matches!(b.unspan(), Value::Var(b)
                        if *b != self.rb && self.function.is_caller_hidden_buf(*b)))),
            _ => false,
        }
    }

    fn admit(&self, bl: &Block) -> Result<Source, &'static str> {
        let ops = bl.operators.as_slice();
        let n = ops.len();
        if n < 4 {
            return Err("the block is too short");
        }
        // The buffer's mint first.
        match ops[0].unspan() {
            Value::Call(d, args)
                if *d == self.ops.database
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(b)) if *b == self.rb) =>
                {}
            _ => return Err("the block does not mint the function's own buffer first"),
        }
        // `return <buffer>` last.
        match ops[n - 1].unspan() {
            Value::Return(r) if matches!(r.unspan(), Value::Var(b) if *b == self.rb) => {}
            _ => return Err("the block does not return the buffer last"),
        }
        // The copy: the first op after the mint that is not a bind or a lifted call's buffer
        // guard ([`Self::before_copy`]).
        let mut i = 1;
        while i < n - 1 && self.before_copy(&ops[i]) {
            i += 1;
        }
        let (src, tp) = match ops[i].unspan() {
            Value::Call(d, args)
                if *d == self.ops.copy
                    && args.len() == 3
                    && matches!(args[1].unspan(), Value::Var(b) if *b == self.rb) =>
            {
                match args[2].unspan() {
                    Value::Int(tp) => (&args[0], *tp),
                    _ => return Err("the copy's type is not a literal"),
                }
            }
            _ => return Err("no copy into the buffer follows the mint"),
        };
        let root = self.source_root(src)?;
        self.owned_local(root)?;
        let known = u16::try_from(tp).map_err(|_| "the copy's type is out of range")?;
        if !self.database.owns_heap(known) {
            return Err("the returned record owns no heap");
        }
        // Everything between the copy and the return is a store free or a text free, and one
        // of the store frees releases the root.
        let mut frees_root = false;
        for op in &ops[i + 1..n - 1] {
            match op.unspan() {
                Value::Call(d, args)
                    if *d == self.ops.free_text
                        && args.len() == 1
                        && matches!(args[0].unspan(), Value::Var(_)) => {}
                Value::Call(d, args)
                    if *d == self.ops.free_if_distinct
                        && args.len() == 2
                        && matches!(args[0].unspan(), Value::Var(_))
                        && matches!(args[1].unspan(), Value::Var(_)) => {}
                Value::Call(d, args)
                    if *d == self.ops.free_ref
                        && args.len() == 1
                        && matches!(args[0].unspan(), Value::Var(_)) => {}
                _ => return Err("a statement between the copy and the return is not a free"),
            }
            if self.free_subject(op) == Some(root) {
                frees_root = true;
            }
        }
        if !frees_root {
            return Err("the block does not free the root");
        }
        // A local that keeps its own buffer as its witness is not compared with the root, so
        // the root's release may not be the one that knows the two for one store.
        let root_witness = ops[i + 1..n - 1].iter().find_map(|op| match op.unspan() {
            Value::Call(d, args)
                if *d == self.ops.free_if_distinct && self.free_subject(op) == Some(root) =>
            {
                match args[1].unspan() {
                    Value::Var(w) => Some(*w),
                    _ => None,
                }
            }
            _ => None,
        });
        if root_witness.is_some()
            && (i + 1..n - 1).any(|k| {
                self.free_subject(&ops[k]) == root_witness
                    && self
                        .released_after(&ops[k], &ops[k + 1..n - 1], root)
                        .is_some()
            })
        {
            return Err("the root's release is guarded by a local that has a buffer of its own");
        }
        // The source must be read before any free runs, which the order above guarantees,
        // and the root must not be named by a bind before the copy other than as its own.
        Ok(Source { root })
    }

    fn apply(&self, bl: &mut Block, src: &Source) {
        let root = src.root;
        let mut ops = std::mem::take(&mut bl.operators);
        let n = ops.len();
        let mut out = Vec::with_capacity(n);
        let mut source: Option<Value> = None;
        let paired: Vec<bool> = (0..n)
            .map(|k| self.released_after(&ops[k], &ops[k + 1..], root).is_some())
            .collect();
        for (k, op) in ops.drain(..).enumerate() {
            if k == 0 || k == n - 1 {
                continue; // the mint and `return <buffer>`
            }
            if source.is_none() {
                match op.unspan() {
                    _ if self.before_copy(&op) => {
                        out.push(op);
                        continue;
                    }
                    Value::Call(d, _) if *d == self.ops.copy => {
                        let Value::Call(_, mut args) = op.unspan().clone() else {
                            unreachable!("matched a call");
                        };
                        source = Some(args.swap_remove(0));
                        continue;
                    }
                    _ => unreachable!("admission checked the shape"),
                }
            }
            // A free after the copy.
            let mut op = op;
            match op.unspan_mut() {
                Value::Call(d, args) if *d == self.ops.free_text => out.push(op),
                Value::Call(d, args) if *d == self.ops.free_if_distinct => {
                    if matches!(args[0].unspan(), Value::Var(x) if *x == root) {
                        continue; // the root's own free: moved out
                    }
                    if paired[k] {
                        out.push(op);
                        continue;
                    }
                    let witness = std::mem::replace(&mut args[1], Value::Var(root));
                    out.push(match witness.unspan() {
                        Value::Var(w) if *w == self.rb || *w == root => op,
                        // The witness says something of its own: a buffer the caller gave,
                        // released only where this frame made another in its place.
                        _ => {
                            let freed = args[0].clone();
                            Value::If(
                                Box::new(Value::Call(
                                    self.ops.distinct_store,
                                    vec![freed, witness],
                                )),
                                Box::new(op),
                                Box::new(Value::Null),
                            )
                        }
                    });
                }
                Value::Call(d, args) if *d == self.ops.free_ref => {
                    if matches!(args[0].unspan(), Value::Var(x) if *x == root) {
                        continue;
                    }
                    *d = self.ops.free_if_distinct;
                    args.push(Value::Var(root));
                    out.push(op);
                }
                _ => unreachable!("admission checked the shape"),
            }
        }
        out.push(Value::Return(Box::new(
            source.expect("admission found the copy"),
        )));
        bl.operators = out;
        bl.name = HANDOVER;
        // The block now yields a handle into the root's store, not a view of the buffer.
        // A nullable result never reaches here (a `-> S?` return has no buffer to admit);
        // the marker is read all the same (`@FR-N-Shape`).
        bl.result = match bl.result.peel_optional() {
            (Type::Reference(d, _), false) => Type::Reference(*d, Deps::none()),
            (Type::Enum(d, true, _), false) => Type::Enum(*d, true, Deps::none()),
            _ => bl.result.clone(),
        };
        let _ = self.data;
    }
}
