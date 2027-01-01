// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-R-LentAnswer` — a call that answers a list inside its argument hands up a view of it
//! where the caller only reads the answer (loft#3171).
//!
//! `fn children(n: N) -> vector<N> { match n { Node { kids } => kids, _ => [] } }` answers a copy
//! (`@FR-F-Ret`, `@FR-B-Copy`), so a walk `for c in children(n) { count(c) }` copies the whole
//! tree below each node it visits.  Such a call names another body of the function,
//! `f@ln<mask>`: an exit that copied a place inside a parameter of the mask into the return
//! buffer answers that place, every other exit builds its answer in the buffer as before.  The
//! caller frees its buffer and never the answer, so nothing at run time asks which exit was
//! taken.
//!
//! The callee writes none of the records its parameters reach.  The caller only reads the answer
//! and the locals that view it, and from the call to the last of those reads nothing it runs can
//! write, move or free a record the answer holds: asked of what the operands' types can hold, as
//! `@FR-R-CopyView` asks it, and of what a called function writes through its parameters.  A part
//! of such a record written under a name of its own (`x = &h.one.k; x = 9`) is asked by that name.
//!
//! Decided after every body is settled, on the final IR.  `LOFT_NO_LENT_ANSWER=1` keeps every
//! copy; `LOFT_TRACE_LENT_ANSWER=1` names each call lent and each one that keeps its copy, with
//! the reason.

use std::collections::{HashMap, HashSet};

use crate::copy_view::{Reach, carries_a_function, operand_reaches, reads_store};
use crate::data::{Data, DefType, Deps, Type, Value};
use crate::database::Stores;
use crate::lent_parts::{LinkTypes, Linked, Parts, follow, lists_read};
use crate::use_analysis::names_a_place;
use crate::variables::Function;

/// Rewrite every admitted call in `fresh`, the functions the scope pass is checking.
pub fn rewrite_program(data: &mut Data, stores: &Stores, fresh: &[u32]) {
    if !crate::keys::lent_answer_enabled() {
        return;
    }
    let links = if crate::keys::lent_parts_enabled() {
        LinkTypes::new(data, stores)
    } else {
        None
    };
    let mut callees = Callees {
        stores,
        links,
        masks: HashMap::new(),
        parts: HashMap::new(),
        twins: HashMap::new(),
    };
    for &d_nr in fresh {
        if data.def_type(d_nr) != DefType::Function {
            continue;
        }
        let mut sites = Vec::new();
        lent_calls(data, d_nr, &mut callees, &mut sites);
        if sites.is_empty() {
            continue;
        }
        // Made while this body is still in place: a function may walk an answer of its own.
        sites.retain(|site| {
            let key = (site.callee, site.lists.is_some());
            if !callees.twins.contains_key(&key)
                && let Some(twin) = other_body(data, &callees, site)
            {
                callees.twins.insert(key, twin);
            }
            callees.twins.contains_key(&key)
        });
        let mut code = std::mem::replace(&mut data.bodies[d_nr as usize].code, Value::Null);
        for site in &sites {
            retarget(
                &mut code,
                site,
                callees.twins[&(site.callee, site.lists.is_some())],
            );
            if let (Some(lists), Some(links)) = (&site.lists, callees.links) {
                follow(&mut code, data, lists);
                let vars = &mut data.bodies[d_nr as usize].variables;
                for &x in lists.iter().chain([&site.buffer]) {
                    let tp = links.list_like(vars.tp(x));
                    vars.set_type(x, tp);
                }
            }
            if let Some(v) = site.answer {
                let vars = &mut data.bodies[d_nr as usize].variables;
                let tp = with_roots(vars.tp(v), &site.roots);
                vars.set_type(v, tp);
            }
        }
        data.bodies[d_nr as usize].code = code;
        let _census = crate::rewrite_census::InBody::enter("ir", data.def(d_nr).name());
        crate::rewrite_census::fired("R-LentAnswer", sites.len());
    }
}

/// `tp` borrowing `roots` beside what it borrows already.
fn with_roots(tp: &Type, roots: &[u16]) -> Type {
    let mut deps = tp.depend();
    for r in roots {
        if !deps.contains(r) {
            deps.push(*r);
        }
    }
    tp.with_deps(&Deps::frame(deps))
}

/// What this pass knows of the functions called: the parameters a body can lend from (none: it
/// cannot), those a list of links it answers lies in, and the bodies made for them.
struct Callees<'a> {
    stores: &'a Stores,
    links: Option<LinkTypes>,
    masks: HashMap<u32, Result<Vec<usize>, &'static str>>,
    parts: HashMap<u32, Result<Vec<usize>, &'static str>>,
    /// By function, and whether the body answers links.
    twins: HashMap<(u32, bool), u32>,
}

/// The body `site` calls in place of its function's own; `None` where that body, which this pass
/// may have changed since it was asked, answers no links now.
fn other_body(data: &mut Data, callees: &Callees, site: &Site) -> Option<u32> {
    if site.lists.is_none() {
        return Some(lent_body(data, site.callee, &callees.masks[&site.callee]));
    }
    let links = callees.links?;
    let buf_at = buffer_at(data, site.callee)?;
    let e = Exits::new(data, site.callee, buffer_of(data, site.callee, buf_at));
    let linked = Parts::linked(&e, site.callee, callees.stores, links).ok()?;
    Some(linked_body(data, site.callee, buf_at, linked, links))
}

/// `f`'s twin that answers links to parts of the parameters in its mask.
fn linked_body(data: &mut Data, f: u32, buf_at: usize, linked: Linked, links: LinkTypes) -> u32 {
    let bits = bits_of(&linked.mask);
    let name = format!("{}@lp{bits}", data.def(f).name());
    let t = data.add_ir_twin(
        f,
        crate::twins::Assumption::LentParts(bits),
        &name,
        "an answer of links to parts of a parameter (@FR-R-LentAnswer)",
    );
    let def = &mut data.definitions[t as usize];
    let buffer = &mut def.attributes[buf_at];
    buffer.typedef = links.list_like(&buffer.typedef);
    let deps = std::iter::once(buf_at).chain(linked.mask.iter().copied());
    def.returned = links
        .list_like(&def.returned)
        .with_deps(&Deps::attrs(deps.map(|p| p as u16).collect()));
    let body = &mut data.bodies[t as usize];
    linked.declare(&mut body.variables);
    body.code = linked.code;
    body.variables.reset_intervals();
    crate::scopes::compute_function_intervals(data, t);
    crate::scopes::assign_function_slots(data, t);
    t
}

fn bits_of(mask: &[usize]) -> u64 {
    mask.iter().fold(0u64, |m, &p| m | 1 << p.min(63))
}

fn buffer_of(data: &Data, f: u32, buf_at: usize) -> u16 {
    let vars = data.body(f).variables();
    vars.var(data.def(f).attributes()[buf_at].var_name())
}

/// One admitted call: `callee(…, buffer)` in the caller.
struct Site {
    callee: u32,
    /// The caller's buffer, which names the call: one buffer is handed to one call.
    buffer: u16,
    /// The local bound to the answer; `None` for an answer read where it is made.
    answer: Option<u16>,
    /// The locals the lent arguments are places in.
    roots: Vec<u16>,
    /// The locals that are the list, for an answer of links; `None` for a place handed up.
    lists: Option<HashSet<u16>>,
}

/// The record a list holds, for a list that can be lent.
pub(crate) fn element_of(tp: &Type) -> Option<u32> {
    // A list that may be absent, or whose elements may be, has a copy that says more than `[]`.
    if tp.is_optional() {
        return None;
    }
    match tp.base() {
        Type::Vector(e, _) if !e.is_optional() => match e.base() {
            Type::Reference(d, _) | Type::Enum(d, true, _) => Some(*d),
            _ => None,
        },
        _ => None,
    }
}

pub(crate) fn var_of(v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(x) => Some(*x),
        _ => None,
    }
}

/// The attribute position of `f`'s hidden return buffer.
fn buffer_at(data: &Data, f: u32) -> Option<usize> {
    let vars = data.body(f).variables();
    let buf = crate::scopes::hidden_return_buffer_var(f, vars, data)?;
    data.def(f)
        .attributes()
        .iter()
        .position(|a| vars.var(a.var_name()) == buf)
}

/// The calls of `d_nr` that may be lent.
fn lent_calls(data: &Data, d_nr: u32, callees: &mut Callees, out: &mut Vec<Site>) {
    let def = data.def(d_nr);
    let mut found: Vec<(Option<u16>, &Value)> = Vec::new();
    find_calls(data.body(d_nr).code(), data, &mut found);
    for (answer, call) in found {
        let Value::Call(f, args) = call.unspan() else {
            continue;
        };
        let verdict = admit(data, d_nr, answer, *f, args, callees);
        let shown = answer.map_or("the answer read in place", |v| {
            data.body(d_nr).variables().name(v)
        });
        match verdict {
            Ok(site) => {
                if crate::keys::trace_lent_answer() {
                    eprintln!(
                        "[lent-answer] fn={} {shown} views what {} answers",
                        def.name(),
                        data.def(*f).name()
                    );
                }
                out.push(site);
            }
            Err(why) => {
                crate::rewrite_census::declined_in("R-LentAnswer", def.name(), shown, why);
                if crate::keys::trace_lent_answer() {
                    eprintln!(
                        "[lent-answer] fn={} {shown} keeps the copy {} answers: {why}",
                        def.name(),
                        data.def(*f).name()
                    );
                }
            }
        }
    }
}

/// Each call answering a list of records that a local is bound to or whose length is read.
fn find_calls<'a>(n: &'a Value, data: &Data, out: &mut Vec<(Option<u16>, &'a Value)>) {
    let answers = |v: &Value| {
        matches!(v.unspan(), Value::Call(f, _)
            if !data.def(*f).is_operator() && element_of(data.def(*f).returned()).is_some())
    };
    match n {
        Value::Set(v, rhs) if answers(rhs) => out.push((Some(*v), rhs)),
        Value::Call(op, args)
            if reads_length(data, *op) && args.len() == 1 && answers(&args[0]) =>
        {
            out.push((None, &args[0]));
        }
        _ => {}
    }
    n.for_each_child(&mut |c| find_calls(c, data, out));
}

fn reads_length(data: &Data, op: u32) -> bool {
    matches!(data.def(op).name(), "t_6vector_len" | "OpLengthVector")
}

/// May this call hand up a view?  The clauses of the caller's side, in order.
fn admit(
    data: &Data,
    d_nr: u32,
    answer: Option<u16>,
    f: u32,
    args: &[Value],
    callees: &mut Callees,
) -> Result<Site, &'static str> {
    if !crate::variants::in_reach(data, d_nr, f) {
        return Err("the function lies in a file compiled apart");
    }
    let by_place = callees
        .masks
        .entry(f)
        .or_insert_with(|| lendable(data, f))
        .clone();
    let by_links = callees.links.map(|links| {
        let stores = callees.stores;
        callees
            .parts
            .entry(f)
            .or_insert_with(|| links_parts(data, f, stores, links))
            .clone()
    });
    // A body that builds a list of parts answers links to them all, the places it hands up too.
    if let Some(Ok(mask)) = &by_links
        && let Ok(site) = admit_from(data, d_nr, answer, f, args, mask, true)
    {
        return Ok(site);
    }
    match (by_place, by_links) {
        (Ok(mask), _) => admit_from(data, d_nr, answer, f, args, &mask, false),
        (Err(_), Some(Ok(mask))) => admit_from(data, d_nr, answer, f, args, &mask, true),
        (Err(NO_PLACE), Some(Err(why))) | (Err(why), _) => Err(why),
    }
}

/// The caller's side for a body that lends from the parameters in `mask`, a place or `links`.
fn admit_from(
    data: &Data,
    d_nr: u32,
    answer: Option<u16>,
    f: u32,
    args: &[Value],
    mask: &[usize],
    links: bool,
) -> Result<Site, &'static str> {
    let vars = data.body(d_nr).variables();
    let code = data.body(d_nr).code();
    let rd = element_of(data.def(f).returned()).ok_or("the answer is no list of records")?;
    let buffer = buffer_at(data, f)
        .and_then(|at| args.get(at))
        .and_then(var_of)
        .ok_or("the call hands no buffer of its own")?;
    if vars.is_argument(buffer) {
        return Err("the answer goes into the caller's own answer");
    }
    if calls_handed(code, buffer) != 1 {
        return Err("the buffer is handed to more than one call");
    }
    let mut roots = Vec::new();
    for &p in mask {
        let root = args
            .get(p)
            .and_then(|a| place_root(a, data))
            .ok_or("an argument is a value made for the call")?;
        if matches!(vars.tp(root).base(), Type::RefVar(_)) {
            return Err("an argument is reached through a `&` parameter");
        }
        if !roots.contains(&root) {
            roots.push(root);
        }
    }
    let mut site = Site {
        callee: f,
        buffer,
        answer,
        roots,
        lists: links.then(HashSet::new),
    };
    let Some(v) = answer else {
        return Ok(site);
    };
    let reach = Reach::new(data, rd);
    let views = views_of(vars, v)?;
    let uses = Uses {
        data,
        views: &views,
    };
    if !uses.reads(code, false) {
        return Err("the answer is used other than by reading");
    }
    if links {
        site.lists = Some(lists_read(code, data, vars, v, &views)?);
    }
    let range = live_range(code, &views, v, &uses).ok_or("a read of it lies outside the block")?;
    let kept = kept_by(vars, &site.roots);
    let parts = PartsWritten {
        data,
        vars,
        record: data.def(rd).returned(),
        views: &views,
        kept: &kept,
        buffers: hidden_parameters(data, d_nr),
    };
    for s in range {
        disturbs(s, &parts, &reach, buffer)?;
    }
    Ok(site)
}

/// How many calls are handed `buffer`.
fn calls_handed(code: &Value, buffer: u16) -> usize {
    let mut n = 0;
    code.walk(&mut |c| {
        if let Value::Call(_, args) = c {
            n += usize::from(args.len() > 1 && args.iter().any(|a| var_of(a) == Some(buffer)));
        }
    });
    n
}

/// The local `a` is a place in: itself, or what a chain of projections starts from.  An index
/// in the chain is read when the call is made.
fn place_root(a: &Value, data: &Data) -> Option<u16> {
    match a.unspan() {
        Value::Var(x) => Some(*x),
        Value::Call(op, args) if names_a_place(data, *op) => place_root(args.first()?, data),
        _ => None,
    }
}

/// `v` and the locals that borrow it, at any depth.  One that is no local record or list, or
/// that a closure holds, would outlive what the reads below are asked of.
fn views_of(vars: &Function, v: u16) -> Result<HashSet<u16>, &'static str> {
    let mut views = HashSet::from([v]);
    loop {
        let more: Vec<u16> = (0..vars.count())
            .filter(|x| {
                !views.contains(x) && vars.tp(*x).depend().iter().any(|d| views.contains(d))
            })
            .collect();
        if more.is_empty() {
            break;
        }
        views.extend(more);
    }
    for &x in &views {
        if vars.is_argument(x) || vars.is_captured(x) {
            return Err("a parameter or a closure holds a view of it");
        }
        if !matches!(
            vars.tp(x).base(),
            Type::Vector(..) | Type::Reference(..) | Type::Enum(_, true, _)
        ) {
            return Err("a text or a tuple is borrowed from it");
        }
    }
    Ok(views)
}

/// The roots, and everything they borrow: a new value for one of these ends the record the
/// answer lies in.
fn kept_by(vars: &Function, roots: &[u16]) -> HashSet<u16> {
    let mut kept: HashSet<u16> = roots.iter().copied().collect();
    let mut open: Vec<u16> = roots.to_vec();
    while let Some(x) = open.pop() {
        for d in vars.tp(x).depend() {
            if d < vars.count() && kept.insert(d) {
                open.push(d);
            }
        }
    }
    kept
}

/// Is every mention of the answer and its views a read?
struct Uses<'a> {
    data: &'a Data,
    views: &'a HashSet<u16>,
}

impl Uses<'_> {
    /// `read`: what stands around `n` reads the value `n` answers, or binds it to a view.
    fn reads(&self, n: &Value, read: bool) -> bool {
        match n.unspan() {
            Value::Var(x) => read || !self.views.contains(x),
            Value::Set(x, rhs) => self.reads(rhs, self.views.contains(x)),
            Value::Call(op, args) => args
                .iter()
                .enumerate()
                .all(|(i, a)| self.reads(a, self.operand_reads(*op, i, read))),
            Value::If(c, t, f) => {
                self.reads(c, false) && self.reads(t, read) && self.reads(f, read)
            }
            Value::Block(b) => self.sequence(&b.operators, read),
            Value::Insert(items) => self.sequence(items, read),
            Value::CallRef(v, _) | Value::TupleGet(v, _) if self.views.contains(v) => false,
            other => {
                let mut ok = true;
                other.for_each_child(&mut |c| ok = ok && self.reads(c, false));
                ok
            }
        }
    }

    fn sequence(&self, ops: &[Value], read: bool) -> bool {
        ops.iter()
            .enumerate()
            .all(|(i, o)| self.reads(o, read && i + 1 == ops.len()))
    }

    /// Does operation `op` only read the value at position `i`?  A projection hands on what it
    /// is read for; a function reads a parameter it neither writes nor answers.
    fn operand_reads(&self, op: u32, i: usize, read: bool) -> bool {
        if names_a_place(self.data, op) {
            return i == 0 && read;
        }
        let def = self.data.def(op);
        if reads_store(def.name()) || reads_length(self.data, op) {
            return true;
        }
        reads_parameter(self.data, op, i)
            && !def
                .returned()
                .depend()
                .iter()
                .any(|&d| usize::from(d) == i || d == u16::MAX)
    }
}

/// Does the loft function `f` only read what its parameter `i` holds?  A function that lies in
/// another file says in its header what it writes, and not what a drop hook of a type of its own
/// may.
fn reads_parameter(data: &Data, f: u32, i: usize) -> bool {
    let def = data.def(f);
    let at = i as u16;
    data.loft_defined(f)
        && !def.is_operator()
        && !data.bodied_elsewhere.contains(&f)
        && !def.name().contains("@mv")
        && def
            .attributes()
            .get(i)
            .is_some_and(|a| !a.hidden && !carries_a_function(data, &a.typedef))
        && !crate::use_analysis::params_written_through(data, f).contains(&at)
        && !crate::use_analysis::hands_to_a_value_call(data, f, at, &mut Vec::new())
}

/// The statements from the bind of `v` to the last mention of a view, in the innermost list of
/// statements that holds them all and answers none of them; the one that holds the bind is
/// there too, unless it is the bind.
fn live_range<'a>(
    code: &'a Value,
    views: &HashSet<u16>,
    v: u16,
    uses: &Uses,
) -> Option<Vec<&'a Value>> {
    fn mentions(n: &Value, views: &HashSet<u16>) -> usize {
        let mut k = 0;
        n.walk(&mut |c| match c {
            Value::Var(x) if views.contains(x) => k += 1,
            Value::Set(x, rhs) if views.contains(x) && !matches!(rhs.unspan(), Value::Null) => {
                k += 1;
            }
            _ => {}
        });
        k
    }
    fn binds(n: &Value, v: u16) -> bool {
        n.any_node(&mut |c| {
            matches!(c, Value::Set(x, rhs) if *x == v && !matches!(rhs.unspan(), Value::Null))
        })
    }
    fn innermost<'a>(
        n: &'a Value,
        views: &HashSet<u16>,
        uses: &Uses,
        total: usize,
    ) -> Option<&'a [Value]> {
        let ops: &[Value] = match n.unspan() {
            Value::Block(b) | Value::Loop(b) => &b.operators,
            Value::Insert(items) => items,
            _ => &[],
        };
        let mut hit = None;
        n.for_each_child(&mut |c| {
            if hit.is_none() && mentions(c, views) == total {
                hit = innermost(c, views, uses, total);
            }
        });
        // A list whose last value is one of them hands it to what stands around it.
        hit.or_else(|| {
            (!ops.is_empty() && ops.last().is_some_and(|l| uses.reads(l, false))).then_some(ops)
        })
    }
    let total = mentions(code, views);
    let ops = innermost(code, views, uses, total)?;
    let i = ops.iter().position(|o| binds(o, v))?;
    let j = ops.iter().rposition(|o| mentions(o, views) > 0)?;
    if ops[..i].iter().any(|o| mentions(o, views) > 0) {
        return None;
    }
    let whole = !matches!(ops[i].unspan(), Value::Set(x, _) if *x == v);
    let mut range: Vec<&Value> = ops[if whole { i } else { i + 1 }..=j].iter().collect();
    // What the last statement does after the last read inside it is past the range too.
    while let Some(last) = range.last().copied()
        && let Value::Block(b) = last.unspan()
        && let Some(k) = b.operators.iter().rposition(|o| mentions(o, views) > 0)
        && !(whole && range.len() == 1)
    {
        range.pop();
        range.extend(&b.operators[..=k]);
    }
    Some(range)
}

/// Can statement `s` write, move or free a record of the reach, or end one of `kept`?
fn disturbs(
    s: &Value,
    parts: &PartsWritten,
    reach: &Reach,
    buffer: u16,
) -> Result<(), &'static str> {
    let &PartsWritten {
        data,
        vars,
        views,
        kept,
        ..
    } = parts;
    let mut why = Ok(());
    s.walk(&mut |n| {
        if why.is_err() {
            return;
        }
        match n {
            // The call itself, whose answer this is.
            Value::Call(_, args)
                if args.len() > 1 && args.iter().any(|a| var_of(a) == Some(buffer)) => {}
            Value::Call(op, args) => {
                let name = data.def(*op).name();
                if reads_store(name) || reads_length(data, *op) || names_a_place(data, *op) {
                    return;
                }
                // A local that holds nothing the roots borrow holds no record of the answer: a
                // call fills it as its buffer, or it is released.
                let apart = |a: &Value| {
                    var_of(a).is_some_and(|x| {
                        !kept.contains(&x) && !views.contains(&x) && !vars.is_argument(x)
                    })
                };
                if name == "OpFreeRef" && args.iter().all(&apart) {
                    return;
                }
                let loft_fn = data.loft_defined(*op) && !name.starts_with("Op");
                for (i, a) in args.iter().enumerate() {
                    let hidden = data.def(*op).attributes().get(i).is_some_and(|p| p.hidden);
                    if parts.handed(*op, i, a, loft_fn)
                        || operand_reaches(a, vars, data, reach)
                            && !(loft_fn && reads_parameter(data, *op, i))
                            && !(loft_fn && hidden && apart(a))
                    {
                        why = Err(if loft_fn {
                            "a call before its last read can write a record of its type"
                        } else {
                            "an operation before its last read can write a record of its type"
                        });
                        return;
                    }
                }
            }
            Value::CallRef(..) => why = Err("a function value is called before its last read"),
            Value::Yield(_) | Value::Parallel(_) => {
                why = Err("the function suspends or forks before its last read");
            }
            Value::Set(x, rhs)
                if !views.contains(x)
                    && (kept.contains(x)
                        // @FR-O-Proxy asks copy: a local that borrows nothing may release what
                        // it held, and the call then keeps its copy.
                        || !matches!(rhs.unspan(), Value::Null)
                            && vars.tp(*x).depend().is_empty()
                            && reach.reaches(vars.tp(*x))) =>
            {
                why = Err("a record of its type is given a new value before its last read");
            }
            Value::Set(x, rhs) if parts.through_a_link(*x, rhs) => {
                why = Err("a `&` link is written before its last read");
            }
            _ => {}
        }
    });
    why
}

/// Is `tp` a `&` type, so that a value of it names a place?
fn links_a_place(tp: &Type) -> bool {
    matches!(tp.base(), Type::RefVar(_))
}

/// Can a value of type `tp` lie inside a record of type `record`?  Asked of what is written under a
/// name of its own: a number by a `&` link, a record or a list by its handle.  A type that is not
/// named here may.
fn holds(data: &Data, record: &Type, tp: &Type) -> bool {
    match tp.base() {
        Type::Reference(d, _) | Type::Enum(d, true, _) => Reach::new(data, *d).reaches(record),
        Type::Vector(elem, _) | Type::RefVar(elem) => holds(data, record, elem),
        Type::Null | Type::Void | Type::Never => false,
        _ => true,
    }
}

/// What may write a part of a record of the answer, whose type holds no such record itself
/// (`@FR-R-LentAnswer`): `x = 9` through a link to a field, `setn(h.one.k)`, `l += [7]` under a name of
/// the list.  Asked by name: a local that nothing borrows holds no part.
struct PartsWritten<'a> {
    data: &'a Data,
    vars: &'a Function,
    record: &'a Type,
    views: &'a HashSet<u16>,
    kept: &'a HashSet<u16>,
    /// The function's own buffers among its parameters, the one of its answer with them.
    buffers: HashSet<u16>,
}

fn hidden_parameters(data: &Data, f: u32) -> HashSet<u16> {
    let vars = data.body(f).variables();
    let all = data.def(f).attributes().iter();
    all.filter(|a| a.hidden)
        .map(|a| vars.var(a.var_name()))
        .collect()
}

impl PartsWritten<'_> {
    /// Is what `x` names its own, and no place in a value that another name holds?  The answer's
    /// own views are read only, which [`Uses`] has asked; a buffer of the function is its own.
    fn own(&self, x: u16) -> bool {
        let mut seen = HashSet::from([x]);
        let mut open = vec![x];
        while let Some(x) = open.pop() {
            if self.buffers.contains(&x) {
                continue;
            }
            let tp = self.vars.tp(x);
            if links_a_place(tp) {
                return false;
            }
            if is_scalar(tp) {
                continue;
            }
            if self.vars.is_argument(x) || self.kept.contains(&x) {
                return false;
            }
            open.extend(tp.depend().into_iter().filter(|d| seen.insert(*d)));
        }
        true
    }

    /// Does `a` name a place in a value of another name, of a type that a record of the answer may
    /// hold?  A place that no local starts is judged by every name in it.
    fn names_a_part(&self, a: &Value) -> bool {
        a.any_node(&mut |n| {
            matches!(n, Value::Var(x) if !self.views.contains(x)
                && !self.own(*x)
                && holds(self.data, self.record, self.vars.tp(*x)))
        })
    }

    /// Is operand `i` of `op` such a place, and may `op` write it?  A `&` parameter is written: one
    /// that is not is refused where it is declared.
    fn handed(&self, op: u32, i: usize, a: &Value, loft_fn: bool) -> bool {
        let def = self.data.def(op);
        let Some(p) = def.attributes().get(i) else {
            return self.names_a_part(a);
        };
        if p.hidden {
            return false;
        }
        if links_a_place(&p.typedef) {
            return !self.own_place(a);
        }
        let read = is_scalar(&p.typedef) || loft_fn && reads_parameter(self.data, op, i);
        !read && self.names_a_part(a)
    }

    /// Is `a` a local's own place, which a `&` parameter may write?
    fn own_place(&self, a: &Value) -> bool {
        match a.unspan() {
            Value::Var(x) => self.own(*x),
            Value::Call(op, args) if self.data.def(*op).name() == "OpCreateStack" => {
                args.first().and_then(var_of).is_some_and(|x| self.own(x))
            }
            Value::Call(op, _) if names_a_place(self.data, *op) => {
                place_root(a, self.data).is_some_and(|x| self.own(x))
            }
            _ => false,
        }
    }

    /// Does `x = rhs` write the place that the link `x` names?  Its first value binds it, to a place.
    fn through_a_link(&self, x: u16, rhs: &Value) -> bool {
        links_a_place(self.vars.tp(x))
            && !self.own(x)
            && !matches!(rhs.unspan(), Value::Null)
            && !matches!(rhs.unspan(), Value::Call(op, _)
                if names_a_place(self.data, *op) || self.data.def(*op).name() == "OpCreateStack")
    }
}

fn is_scalar(tp: &Type) -> bool {
    matches!(
        tp.base(),
        Type::Integer(_)
            | Type::Boolean
            | Type::Float
            | Type::Single
            | Type::Character
            | Type::Text(_)
            | Type::Enum(_, false, _)
    )
}

/// The parameters a body can lend from: those with a place that some exit copies into the
/// return buffer.  The clauses of the callee's side.
fn lendable(data: &Data, f: u32) -> Result<Vec<usize>, &'static str> {
    let buf_at = plain_body(data, f)?;
    let buf = buffer_of(data, f, buf_at);
    let mut masked: Vec<usize> = Vec::new();
    let mut code = data.body(f).code().clone();
    lend_exits(&mut code, true, &Exits::new(data, f, buf), &mut masked);
    if masked.is_empty() {
        return Err(NO_PLACE);
    }
    leaves_be(data, f, buf_at)?;
    masked.sort_unstable();
    Ok(masked)
}

const NO_PLACE: &str = "no exit answers a place in a parameter";

/// The parameters whose parts a body builds its answer of.
fn links_parts(
    data: &Data,
    f: u32,
    stores: &Stores,
    links: LinkTypes,
) -> Result<Vec<usize>, &'static str> {
    let buf_at = plain_body(data, f)?;
    let e = Exits::new(data, f, buffer_of(data, f, buf_at));
    let linked = Parts::linked(&e, f, stores, links)?;
    leaves_be(data, f, buf_at)?;
    Ok(linked.mask)
}

/// The attribute position of the buffer of a function whose body this pass may read and copy.
fn plain_body(data: &Data, f: u32) -> Result<usize, &'static str> {
    let def = data.def(f);
    if def.def_type != DefType::Function
        || data.bodied_elsewhere.contains(&f)
        || matches!(data.body(f).code(), Value::Null)
        || !def.rust.is_empty()
        || !def.native.is_empty()
        || !def.type_params.is_empty()
        || def.closure_record != u32::MAX
        || def.returned_ref
        || def.name().contains('@')
    {
        return Err("the function has no plain body of its own");
    }
    element_of(def.returned()).ok_or("the answer is no list of records")?;
    buffer_at(data, f).ok_or("the function builds its answer in no buffer")
}

/// The body writes none of the records its answer may hold.
fn leaves_be(data: &Data, f: u32, buf_at: usize) -> Result<(), &'static str> {
    let def = data.def(f);
    let rd = element_of(def.returned()).ok_or("the answer is no list of records")?;
    if data.body(f).code().any_node(&mut |n| {
        matches!(
            n,
            Value::Yield(_) | Value::Parallel(_) | Value::CallRef(..) | Value::FnRef(..)
        )
    }) {
        return Err("the function suspends, forks or calls a function value");
    }
    let reach = Reach::new(data, rd);
    let record = data.def(rd).returned();
    for (i, a) in def.attributes().iter().enumerate() {
        let writes = || links_a_place(&a.typedef) || !reads_parameter(data, f, i);
        if i != buf_at
            && !a.hidden
            && (reach.reaches(&a.typedef) || holds(data, record, &a.typedef))
            && writes()
        {
            return Err("the function writes what a parameter reaches");
        }
    }
    if hook_reaches(data, &reach) {
        return Err("a drop hook of the program can write a record of its type");
    }
    Ok(())
}

/// Is there a type with a drop hook whose values reach the records of `reach`?  Its hook runs
/// where a value is let go, which no statement shows.
fn hook_reaches(data: &Data, reach: &Reach) -> bool {
    (0..data.definitions()).any(|d| {
        let own = match data.def_type(d) {
            DefType::Struct | DefType::EnumValue => Type::Reference(d, Deps::none()),
            DefType::Enum => Type::Enum(d, true, Deps::none()),
            _ => return false,
        };
        data.drop_hook_nr(d) != u32::MAX && reach.reaches(&own)
    })
}

/// What an exit is judged with: the body's locals, and which of them name a place in a
/// parameter.
pub(crate) struct Exits<'a> {
    pub(crate) data: &'a Data,
    clear: u32,
    pub(crate) append: u32,
    pub(crate) replace: u32,
    pub(crate) buf: u16,
    /// Per local, the parameters its every bind is a place in.
    pub(crate) homes: HashMap<u16, Vec<usize>>,
}

impl<'a> Exits<'a> {
    fn new(data: &'a Data, f: u32, buf: u16) -> Self {
        let def = data.def(f);
        let vars = data.body(f).variables();
        let mut homes: HashMap<u16, Vec<usize>> = def
            .attributes()
            .iter()
            .enumerate()
            .filter(|(_, a)| !a.hidden && !matches!(a.typedef.base(), Type::RefVar(_)))
            .map(|(i, a)| (vars.var(a.var_name()), vec![i]))
            .collect();
        let mut binds: HashMap<u16, Vec<&Value>> = HashMap::new();
        data.body(f).code().walk(&mut |n| {
            if let Value::Set(x, rhs) = n
                && !matches!(rhs.unspan(), Value::Null)
            {
                binds.entry(*x).or_default().push(rhs);
            }
        });
        // A parameter given a new value names another record from there on.
        homes.retain(|p, _| !binds.contains_key(p));
        let mut grew = true;
        while grew {
            grew = false;
            for (x, all) in &binds {
                // @FR-O-Proxy asks copy: a local that borrows nothing has no home in a parameter,
                // and its exit builds the answer in the buffer.
                if homes.contains_key(x) || vars.is_argument(*x) || vars.tp(*x).depend().is_empty()
                {
                    continue;
                }
                let mut from = Vec::new();
                if all.iter().all(|r| home_of(r, data, &homes, &mut from)) {
                    homes.insert(*x, from);
                    grew = true;
                }
            }
        }
        Exits {
            data,
            clear: data.def_nr("OpClearVector"),
            append: data.def_nr("OpAppendVector"),
            replace: data.def_nr("OpReplaceVector"),
            buf,
            homes,
        }
    }

    /// `op(buf, …)`.
    fn on_buffer(&self, n: &Value, op: u32) -> bool {
        matches!(n.unspan(), Value::Call(o, a)
            if *o == op && a.first().and_then(var_of) == Some(self.buf))
    }
}

/// Is `v` a place in a parameter?  The parameters are added to `from`.
pub(crate) fn home_of(
    v: &Value,
    data: &Data,
    homes: &HashMap<u16, Vec<usize>>,
    from: &mut Vec<usize>,
) -> bool {
    match v.unspan() {
        Value::Var(x) => homes.get(x).is_some_and(|h| {
            for p in h {
                if !from.contains(p) {
                    from.push(*p);
                }
            }
            true
        }),
        Value::Call(op, args) if names_a_place(data, *op) => {
            args.first().is_some_and(|a| home_of(a, data, homes, from))
        }
        // The step of a walk, `{ i = i + 1; <list>[i] }`: the element it stands on.
        Value::Block(b) if b.name == "iter next" => b
            .operators
            .last()
            .is_some_and(|l| home_of(l, data, homes, from)),
        // `{ x = <place>; if !x { panic }; x }`, an element that must be there.
        Value::Block(b) => b
            .operators
            .last()
            .is_some_and(|l| matches!(l.unspan(), Value::Var(_)) && home_of(l, data, homes, from)),
        _ => false,
    }
}

/// Every exit that empties the buffer, copies a place into it and answers it, answers the place.
///
/// `answers`: the value of `n` is the function's answer.  A body that releases a local of its own
/// at its end runs its arms as a statement and then answers the buffer, and an arm there that
/// left the buffer empty would answer nothing.
fn lend_exits(n: &mut Value, answers: bool, e: &Exits, masked: &mut Vec<usize>) {
    match n.unspan_mut() {
        Value::Block(b) => lend_list(&mut b.operators, answers, e, masked),
        Value::Insert(items) => lend_list(items, answers, e, masked),
        Value::If(test, then, otherwise) => {
            lend_exits(test, false, e, masked);
            lend_exits(then, answers, e, masked);
            lend_exits(otherwise, answers, e, masked);
        }
        Value::Return(inner) => lend_exits(inner, true, e, masked),
        other => other.for_each_child_mut(&mut |c| lend_exits(c, false, e, masked)),
    }
}

fn lend_list(ops: &mut Vec<Value>, answers: bool, e: &Exits, masked: &mut Vec<usize>) {
    lend_copy(ops, answers, e, masked);
    let last = ops.len().wrapping_sub(1);
    for (i, o) in ops.iter_mut().enumerate() {
        lend_exits(o, answers && i == last, e, masked);
    }
}

fn lend_copy(ops: &mut Vec<Value>, answers: bool, e: &Exits, masked: &mut Vec<usize>) {
    let Some(k) = ops
        .iter()
        .rposition(|o| e.on_buffer(o, e.append) || e.on_buffer(o, e.replace))
    else {
        return;
    };
    let clears = !e.on_buffer(&ops[k], e.append);
    let emptied = clears || k > 0 && e.on_buffer(&ops[k - 1], e.clear);
    if !emptied {
        return;
    }
    let Value::Call(_, args) = ops[k].unspan() else {
        return;
    };
    let place = args[1].clone();
    let mut from = Vec::new();
    if !home_of(&place, e.data, &e.homes, &mut from) {
        return;
    }
    let (_, after) = ops.split_at_mut(k + 1);
    if !answers_after(after, answers, e, &place) {
        return;
    }
    ops.drain(if clears { k } else { k - 1 }..=k);
    for p in from {
        if !masked.contains(&p) {
            masked.push(p);
        }
    }
}

/// `after` releases what the body made and answers the buffer: it answers `place` instead.
fn answers_after(after: &mut [Value], answers: bool, e: &Exits, place: &Value) -> bool {
    let Some((last, frees)) = after.split_last_mut() else {
        return false;
    };
    let free = |o: &Value| {
        matches!(o.unspan(), Value::Line(_) | Value::Null)
            || matches!(o.unspan(), Value::Call(op, _)
                if e.data.def(*op).name().starts_with("OpFree"))
    };
    if !frees.iter().all(free) {
        return false;
    }
    match last.unspan_mut() {
        Value::Insert(items) => answers_after(items, answers, e, place),
        Value::Return(inner) if var_of(inner) == Some(e.buf) => {
            **inner = place.clone();
            true
        }
        Value::Var(x) if answers && *x == e.buf => {
            *last = place.clone();
            true
        }
        _ => false,
    }
}

/// `f`'s twin that lends: its exits answer the places, and its return names the parameters they
/// lie in beside the buffer.
fn lent_body(data: &mut Data, f: u32, mask: &Result<Vec<usize>, &'static str>) -> u32 {
    let mask = mask
        .as_ref()
        .expect("a call is admitted for a body that lends");
    let bits = bits_of(mask);
    let name = format!("{}@ln{bits}", data.def(f).name());
    let t = data.add_ir_twin(
        f,
        crate::twins::Assumption::Lent(bits),
        &name,
        "an answer lent from a parameter (@FR-R-LentAnswer)",
    );
    let buf_at = buffer_at(data, f).expect("a lending body has a buffer");
    let vars = data.body(t).variables();
    let buf = vars.var(data.def(t).attributes()[buf_at].var_name());
    let params: Vec<u16> = mask
        .iter()
        .map(|&p| vars.var(data.def(t).attributes()[p].var_name()))
        .collect();
    let mut code = std::mem::replace(&mut data.bodies[t as usize].code, Value::Null);
    lend_exits(&mut code, true, &Exits::new(data, f, buf), &mut Vec::new());
    name_parameters(&mut code, buf, &params);
    data.bodies[t as usize].code = code;
    let def = &mut data.definitions[t as usize];
    let mut deps: Vec<u16> = vec![buf_at as u16];
    deps.extend(mask.iter().map(|&p| p as u16));
    def.returned = def.returned.with_deps(&Deps::attrs(deps));
    t
}

/// Every block that answers the buffer may answer a place in one of `params`.
fn name_parameters(n: &mut Value, buf: u16, params: &[u16]) {
    if let Value::Block(b) | Value::Loop(b) = n.unspan_mut()
        && matches!(b.result.base(), Type::Vector(..))
        && !b.result.depend().is_empty()
    {
        let mut deps = b.result.depend();
        if !deps.contains(&buf) {
            deps.push(buf);
        }
        for p in params {
            if !deps.contains(p) {
                deps.push(*p);
            }
        }
        b.result = b.result.with_deps(&Deps::frame(deps));
    }
    n.for_each_child_mut(&mut |c| name_parameters(c, buf, params));
}

/// The call of `site` names `twin`.
fn retarget(n: &mut Value, site: &Site, twin: u32) {
    if let Value::Call(f, args) = n
        && *f == site.callee
        && args.iter().any(|a| var_of(a) == Some(site.buffer))
    {
        *f = twin;
    }
    n.for_each_child_mut(&mut |c| retarget(c, site, twin));
}
