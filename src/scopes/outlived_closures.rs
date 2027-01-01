// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@C220`, `@FR-L-CapOwn` (loft#3402) — what a call puts a closure in does not outlive the closure
//! that one calls.
//!
//! `fn held(f: fn() -> integer) -> H { H { h: fn() -> integer { f() } } }`: the struct holds a
//! closure that calls `f`, and `f` stays its caller's to release.  In `if c { f = made(5); o =
//! held(f) }` with `o` from outside the block, the block's end releases it while `o.h()` still
//! calls it.  The same goes for a struct or a closure the call was given by `&`.
//!
//! The text says who releases what: a closure a call made ends with the name it is given, or with
//! the block of the call that takes it, and one written here with the pass of the loop around its
//! name, or else with the function.  A second name ends with the first, and a parameter's closure is
//! the caller's.
//! `LOFT_NO_OUTLIVED_CLOSURE_REFUSAL=1` withholds the refusals.

use super::reshape_refusals::ReshapeRefusal;
use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashSet as HashSet;
use crate::variables::Function;

/// Parameter `closure` of a function is called by a closure that parameter `holder` holds after a
/// call, or, with `itself`, is that closure on some of its paths.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct Held {
    pub(crate) closure: usize,
    pub(crate) holder: usize,
    pub(crate) itself: bool,
}

/// The closure a call or a build is handed: a local or parameter, or one nothing names, written
/// there (by its record) or made by a call.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Source {
    Name(u16),
    Record(u16),
    Made,
}

/// A block or loop of the text: its number in the body, and whether it is a loop.
type Around = (u32, bool);

/// A closure put where `holder` keeps it, on `line`, inside the blocks `path`.
struct Put {
    closure: Source,
    holder: u16,
    itself: bool,
    /// The function whose call puts it there, `None` for a build.
    by: Option<u32>,
    line: u32,
    path: Vec<Around>,
    /// How many of the body's assignments the text writes ahead of it.
    after: usize,
}

/// What one body does with its closures and with the places that hold one.
struct Places<'a> {
    data: &'a Data,
    vars: &'a Function,
    asked: &'a HashSet<u32>,
    set_slot: u32,
    closure_of: u32,
    copy: u32,
    sets: Vec<(u16, &'a Value, Vec<Around>)>,
    copies: Vec<(u16, u16)>,
    /// The parameter or local each closure record captures.
    captures: Vec<(u16, u16)>,
    puts: Vec<Put>,
    path: Vec<Around>,
    blocks: u32,
    line: u32,
}

/// The local a place lies in: `o` of `OpCreateStack(o)` and of `OpGetField(OpGetField(o, …), …)`.
fn base(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(o) => Some(*o),
        Value::Call(_, args) => base(args.first()?),
        Value::Block(b) => base(b.operators.last()?),
        _ => None,
    }
}

/// The closure `v` is, by its name, by its record, or made by the call `v`.
fn source(v: &Value, data: &Data) -> Option<Source> {
    match v.unspan() {
        Value::Var(x) => Some(Source::Name(*x)),
        Value::FnRef(_, record, _) if *record != u16::MAX => Some(Source::Record(*record)),
        Value::Block(b) if matches!(b.name, "fn_ref_with_closure" | "given closure") => {
            source(b.operators.last()?, data)
        }
        Value::Call(g, args) if is_closure(data.def(*g).returned()) => {
            let gives = crate::closure_copy::gives(data, *g, &mut HashSet::default());
            match gives.params.as_slice() {
                [] => gives.own.then_some(Source::Made),
                // The closure it was given, under the name the caller has for it.
                [p] if !gives.own && !gives.captured => source(args.get(usize::from(*p))?, data),
                _ => None,
            }
        }
        _ => None,
    }
}

fn is_closure(t: &Type) -> bool {
    matches!(t.base(), Type::Function(..))
}

impl<'a> Places<'a> {
    fn of(data: &'a Data, d: u32, asked: &'a HashSet<u32>) -> Self {
        let def = data.def(d);
        let def_body = data.body(d);
        let mut out = Places {
            data,
            vars: &def_body.variables,
            asked,
            set_slot: data.def_nr("OpSetDbRef"),
            closure_of: data.def_nr("OpFnRefClosure"),
            copy: data.def_nr("OpCopyRecord"),
            sets: Vec::new(),
            copies: Vec::new(),
            captures: Vec::new(),
            puts: Vec::new(),
            path: Vec::new(),
            blocks: 0,
            line: def.position.line,
        };
        out.walk(&def_body.code, None);
        out
    }

    /// Read `n`, whose value is assigned to `to`.
    fn walk(&mut self, n: &'a Value, to: Option<u16>) {
        match n.unspan() {
            Value::Set(t, rhs) => {
                self.sets.push((*t, rhs, self.path.clone()));
                self.set(*t, rhs);
                self.walk(rhs, Some(*t));
            }
            Value::Block(b) => {
                // A block the compiler made of a value is no scope of the text.
                let scope = matches!(b.name, "block" | "For block" | "match_arm");
                let line = self.line;
                if scope {
                    self.blocks += 1;
                    self.path.push((self.blocks, false));
                }
                self.list(&b.operators, to);
                if scope {
                    self.path.pop();
                }
                self.line = line;
            }
            Value::Loop(b) => {
                self.blocks += 1;
                self.path.push((self.blocks, true));
                self.list(&b.operators, None);
                self.path.pop();
            }
            Value::Insert(ops) => self.list(ops, to),
            Value::If(test, then, other) => {
                self.walk(test, None);
                self.walk(then, to);
                self.walk(other, to);
            }
            Value::Call(g, args) => {
                self.call(*g, args, to);
                for a in args {
                    self.walk(a, None);
                }
            }
            other => other.for_each_child(&mut |c| self.walk(c, None)),
        }
    }

    fn list(&mut self, ops: &'a [Value], to: Option<u16>) {
        for (i, o) in ops.iter().enumerate() {
            if let Value::Line(l) = o.unspan() {
                self.line = *l;
            }
            self.walk(o, if i + 1 == ops.len() { to } else { None });
        }
    }

    fn put(&mut self, closure: Source, holder: u16, itself: bool, by: Option<u32>) {
        self.puts.push(Put {
            closure,
            holder,
            itself,
            by,
            line: self.line,
            path: self.path.clone(),
            after: self.sets.len(),
        });
    }

    /// A closure given to a `&` parameter: the one a parameter holds, or one that calls it.
    fn set(&mut self, t: u16, rhs: &Value) {
        if !matches!(self.vars.tp(t).base(), Type::RefVar(inner) if is_closure(inner)) {
            return;
        }
        match rhs.unspan() {
            Value::Call(g, args) => {
                for p in super::wrapped_builds::wrapped_params(self.data, *g) {
                    if let Some(c) = args.get(p).and_then(|a| source(a, self.data)) {
                        self.put(c, t, false, None);
                    }
                }
            }
            v => {
                if let Some(c) = source(v, self.data)
                    && c != Source::Made
                {
                    self.put(c, t, matches!(c, Source::Name(_)), None);
                }
            }
        }
    }

    /// The local a struct copy reads: named, or the buffer of the call that answers it.
    fn copied(&self, v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Block(b) => self.copied(b.operators.last()?),
            Value::Call(g, args) => match self.data.def(*g).hidden_return_buffer_attr() {
                Some(at) => base(args.get(at)?),
                None => base(v),
            },
            _ => base(v),
        }
    }

    fn call(&mut self, g: u32, args: &'a [Value], to: Option<u16>) {
        if g == self.set_slot
            && let [record, _, value, ..] = args
            && let (Value::Var(r), Value::Call(read, of)) = (record.unspan(), value.unspan())
            && *read == self.closure_of
            && let Some(Value::Var(x)) = of.first().map(Value::unspan)
        {
            self.captures.push((*r, *x));
            return;
        }
        if g == self.copy
            && let [from, place, ..] = args
            && let (Some(from), Some(place)) = (self.copied(from), base(place))
        {
            self.copies.push((from, place));
            return;
        }
        if !args.iter().any(|a| self.hands_a_closure(a)) {
            return;
        }
        for h in held_through(self.data, g, self.asked) {
            let Some(c) = args.get(h.closure).and_then(|a| source(a, self.data)) else {
                continue;
            };
            let buffer = self.data.def(g).attributes()[h.holder].hidden;
            let lent = args.get(h.holder).and_then(base);
            let holders = match (buffer, to) {
                (true, Some(t)) => [Some(t), lent.filter(|v| self.vars.is_argument(*v))],
                _ => [lent, None],
            };
            for t in holders.into_iter().flatten() {
                // `put(a, a)`: one name before and after.
                if h.itself && c == Source::Name(t) {
                    continue;
                }
                self.put(c, t, h.itself, Some(g));
            }
        }
    }

    fn hands_a_closure(&self, a: &Value) -> bool {
        match source(a, self.data) {
            Some(Source::Name(x)) => is_closure(self.vars.tp(x)),
            Some(Source::Record(_) | Source::Made) => true,
            None => false,
        }
    }

    /// The closures a struct built here holds: the record lies in the place it was made in.
    fn built_in_place(&mut self) {
        let mut found = Vec::new();
        for (r, rhs, _) in &self.sets {
            if let Value::Call(..) = rhs.unspan()
                && !is_closure(self.vars.tp(*r))
                && let Some(host) = base(rhs)
            {
                for (record, x) in &self.captures {
                    if record == r {
                        found.push((Source::Name(*x), host, false));
                    }
                }
            }
        }
        // A closure record of its own, given to a `&` parameter.
        for p in &self.puts {
            if let Source::Record(r) = p.closure {
                for (record, x) in &self.captures {
                    if *record == r {
                        found.push((Source::Name(*x), p.holder, false));
                    }
                }
            }
        }
        for (closure, holder, itself) in found {
            self.put(closure, holder, itself, None);
        }
    }

    /// The one value local `v` is given, `None` for several.
    fn only_value(&self, v: u16) -> Option<&'a Value> {
        let mut given = self
            .sets
            .iter()
            .filter(|(t, rhs, _)| *t == v && !matches!(rhs.unspan(), Value::Null));
        let first = given.next()?.1;
        given.next().is_none().then_some(first)
    }

    /// The name whose closure `x` is a second name of.
    fn first_name(&self, x: u16) -> u16 {
        let mut at = x;
        while !self.vars.is_argument(at)
            && !self.vars.name(at).starts_with("_mv_")
            && let Some(Value::Var(y)) = self.only_value(at).map(Value::unspan)
            && *y != at
        {
            at = *y;
        }
        at
    }

    /// The places the struct or closure in `holder` reaches: a struct given one value is what it
    /// is copied into.
    fn reached(&self, holder: u16) -> Vec<u16> {
        let mut out = vec![holder];
        let mut at = 0;
        while let Some(&h) = out.get(at) {
            at += 1;
            let own = self.vars.name(h).starts_with("__");
            if self.vars.is_argument(h) || (!own && self.only_value(h).is_none()) {
                continue;
            }
            let copied = self
                .copies
                .iter()
                .filter(|(from, _)| *from == h)
                .map(|c| c.1);
            let named = self
                .sets
                .iter()
                .filter(|(_, rhs, _)| matches!(rhs.unspan(), Value::Var(y) if *y == h))
                .map(|s| s.0);
            for t in copied.chain(named).collect::<Vec<u16>>() {
                if !out.contains(&t) && !self.vars.name(t).starts_with("__disp") {
                    out.push(t);
                }
            }
        }
        // A buffer of the compiler's own is no place of the text.
        out.retain(|h| self.vars.is_argument(*h) || !self.vars.name(*h).starts_with("__"));
        out
    }
}

impl Places<'_> {
    /// How deep in the blocks around `p` local `v` begins: 0 for a parameter, 1 for the body.  A
    /// block beside `p` may bind a local of the same name, which is one variable here.
    fn depth(&self, v: u16, p: &Put) -> Option<usize> {
        if self.vars.is_argument(v) {
            return Some(0);
        }
        self.sets[..p.after]
            .iter()
            .filter(|(t, _, path)| *t == v && p.path.starts_with(path))
            .map(|(_, _, path)| path.len())
            .min()
    }

    /// How deep in the blocks around `p` its closure ends; `None` for one this function does not
    /// release.
    fn ends_at(&self, p: &Put) -> Option<usize> {
        let pass = |depth: usize| {
            let around = p.path[..depth].iter().rposition(|(_, looped)| *looped);
            around.map_or(1, |l| l + 1)
        };
        match p.closure {
            Source::Record(_) => Some(pass(p.path.len())),
            Source::Made => Some(p.path.len()),
            Source::Name(x) => {
                let first = self.first_name(x);
                if self.vars.is_argument(first) {
                    return None;
                }
                let depth = self.depth(first, p)?;
                self.sets[..p.after]
                    .iter()
                    .filter(|(t, _, _)| *t == first)
                    .filter_map(|(_, rhs, _)| match source(rhs, self.data)? {
                        Source::Made => Some(depth),
                        Source::Record(_) => Some(pass(depth)),
                        Source::Name(_) => None,
                    })
                    .max()
            }
        }
    }
}

/// The parameters of `g` that end up called by what another one holds.
pub(crate) fn held_by(data: &Data, g: u32) -> Vec<Held> {
    held_through(data, g, &HashSet::default())
}

/// [`held_by`], with the functions of `asked` being answered already: one met again on the way adds
/// nothing its other calls do not.
fn held_through(data: &Data, g: u32, asked: &HashSet<u32>) -> Vec<Held> {
    if let Some(fact) = super::placed_fact(data, g, super::FACT_HELD_BY) {
        let one = |t: &str| {
            let mut parts = t.split(':');
            Some(Held {
                closure: parts.next()?.parse().ok()?,
                holder: parts.next()?.parse().ok()?,
                itself: parts.next()? == "1",
            })
        };
        return fact
            .map(|t| t.split(' ').filter_map(one).collect())
            .unwrap_or_default();
    }
    let def = data.def(g);
    let def_body = data.body(g);
    if !def.is_loft_defined(def_body)
        || matches!(def_body.code.unspan(), Value::Null)
        || asked.contains(&g)
        || !def.attributes().iter().any(|a| is_closure(&a.typedef))
    {
        return Vec::new();
    }
    let mut further = asked.clone();
    further.insert(g);
    let mut places = Places::of(data, g, &further);
    places.built_in_place();
    let vars = &def_body.variables;
    let parameter = |v: u16| {
        let name = vars.name(v);
        vars.is_argument(v)
            .then(|| def.attributes().iter().position(|a| a.name == name))
            .flatten()
    };
    let mut out: Vec<Held> = Vec::new();
    for p in &places.puts {
        let Source::Name(x) = p.closure else {
            continue;
        };
        let Some(closure) = parameter(places.first_name(x)) else {
            continue;
        };
        for holder in places.reached(p.holder).into_iter().filter_map(parameter) {
            let one = Held {
                closure,
                holder,
                itself: p.itself,
            };
            if closure != holder && !out.contains(&one) {
                out.push(one);
            }
        }
    }
    out
}

/// The refusals of definition `d`.
pub(super) fn refusals(data: &Data, d: u32) -> Vec<ReshapeRefusal> {
    let def = data.def(d);
    let def_body = data.body(d);
    if crate::env_once!(crate::keys::env_set("LOFT_NO_OUTLIVED_CLOSURE_REFUSAL"))
        || !matches!(def.def_type, DefType::Function)
        || matches!(def_body.code, Value::Null)
        // A twin's calls are those of the function it was made from.
        || def.name.contains('@')
    {
        return Vec::new();
    }
    let asked = HashSet::default();
    let places = Places::of(data, d, &asked);
    let mut told: HashSet<(u16, u32)> = HashSet::default();
    let mut out = Vec::new();
    for p in &places.puts {
        let (Some(by), Some(ends)) = (p.by, places.ends_at(p)) else {
            continue;
        };
        let Some(holder) = places
            .reached(p.holder)
            .into_iter()
            .find(|h| places.depth(*h, p).is_some_and(|at| p.itself || at < ends))
        else {
            continue;
        };
        if told.insert((holder, p.line)) {
            out.push(ReshapeRefusal {
                file: def.position.file.to_string(),
                line: p.line,
                message: message(data, def, def_body, p, holder, by),
            });
        }
    }
    out
}

fn message(
    data: &Data,
    def: &crate::data::Definition,
    def_body: &crate::data::Body,
    p: &Put,
    holder: u16,
    by: u32,
) -> String {
    let vars = &def_body.variables;
    let spelled = |v: u16| {
        let name = vars.name(v);
        name.split('#').next().unwrap_or(name).to_string()
    };
    let named = match p.closure {
        Source::Name(x) if !vars.name(x).starts_with('_') => Some(spelled(x)),
        _ => None,
    };
    let g = data.def(by).original_name();
    if p.itself {
        let f = named.unwrap_or_else(|| "the closure".to_string());
        return format!(
            "`{g}` may give `{h}` the closure it is handed, which then has one owner or two — answer \
             the closure instead, or choose here (`if … {{ {h} = {f} }}`)",
            h = spelled(holder)
        );
    }
    let attribute = def
        .attributes()
        .iter()
        .find(|a| vars.is_argument(holder) && a.name == vars.name(holder));
    let calls = named.as_ref().map_or_else(
        || "a closure this line makes".to_string(),
        |f| format!("`{f}`"),
    );
    if let Some(a) = attribute {
        let keeps = if a.hidden {
            "what this function answers".to_string()
        } else {
            format!("`{}`, which is the caller's,", spelled(holder))
        };
        return format!(
            "{keeps} cannot keep a closure that calls {calls}: that one is released when this \
             function ends — make it in the caller, beside what keeps it, and take it as a \
             parameter (`f: fn(…)`)"
        );
    }
    let h = spelled(holder);
    named.map_or_else(
        || {
            format!(
                "`{h}` is from outside this block, so it cannot keep a closure that calls one \
                 made here: that one is released at the block's end — give it a name that is \
                 bound first beside `{h}`"
            )
        },
        |f| {
            format!(
                "`{h}` is from outside the block of `{f}`, so it cannot keep a closure that calls \
                 `{f}`: that one is released at the block's end — bind `{f}` first beside `{h}`, \
                 ahead of the block"
            )
        },
    )
}
