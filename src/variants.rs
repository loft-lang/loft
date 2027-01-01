// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@PLN239` P4 S4 — one compiled body per use of a call: the MOVED variant.
//!
//! A call site names one body, chosen at compile time from the source definition and one mode
//! per parameter; two sites with the same definition and modes name the same body, and nothing
//! is passed or tested at run time to tell the bodies apart
//! (`doc/claude/plans/239-runtime-lifetime-removal/p4-variant-registry.md`).  The bodies are
//! IR twins (`@FR-Fact-Twin`, [`crate::twins`]); the key is the source definition and the mask
//! of moved parameters, spelled into the name as `<key>@mv<mask>` so every image of the program
//! carries it ([`crate::data::Definition::moved_params`]).
//!
//! The first use is a local stored back, `t = f(t)`.  The shared body (`@FR-F-ParamHeap`: a
//! parameter's store is the caller's) leaves the caller a test after the call: free the store
//! `t` held unless the answer names it.  The moved body owns that store instead: its parameter
//! is bound at entry, as itself (`OpRefAlias`, no copy), to an owned local, which the scope pass
//! frees on every exit that does not answer it and hands up on the exits that do.  The caller
//! then displaces nothing (`bind_lowering::re_bind`).  The move is `(F-ParamHeap)` implemented,
//! not a rule beside it: it is taken only where no program can tell — no other argument of the
//! call reaches the store (`probes/p4/q3-sibling-store-back.loft`), and every exit of the callee
//! answers the parameter itself or a value that does not borrow it.
//!
//! A fn-ref local stored back, `f = keep(f)`, moves the same way (`@FR-L-CapOwn`): the
//! parameter is bound to an owned fn-ref local, freed with its closure on the exits that do not
//! answer it.  It moves even where no exit answers it, since its shared bind asks at run time
//! whether the answer is the closure it displaced.
//!
//! `@FR-R-Rebind` has the first claim on the same site: where the local's own record can be
//! the call's buffer, the callee writes it in place and no store is freed or minted, so a dense
//! local handed to a callee with an unpromoted `__retbuf` is left to it.
//! `LOFT_NO_MOVED_VARIANT=1` keeps the shared body; `LOFT_MOVED_VARIANT=report` names each
//! site and why it was or was not moved.

pub(crate) mod by_value;
mod exit_owner;

use crate::data::{Data, DefType, Type, Value};
use crate::fxhash::FxHashMap as HashMap;
use crate::fxhash::FxHashSet as HashSet;
use crate::use_analysis::Own;
use crate::variables::Function;

/// Retarget every `t = f(t)` in `fresh` (and in the variants this builds, closed under their
/// own calls) to `f`'s moved variant where the move cannot be observed.  Answers the variants
/// built, which the caller adds to the functions its pass checks.
///
/// # Panics
/// When the deciding and the retargeting walk meet another number of sites in a function: a
/// decision would land on another call.
pub fn rewrite_program(
    data: &mut Data,
    database: &crate::database::Stores,
    fresh: &[u32],
) -> Vec<u32> {
    if crate::keys::moved_variant_off() {
        return Vec::new();
    }
    let mut made: Vec<u32> = Vec::new();
    let mut built: HashMap<(u32, u64, bool), u32> = HashMap::default();
    let mut queue: Vec<u32> = fresh.to_vec();
    let mut at = 0;
    let mut handed: Vec<u64> = if data.per_file {
        by_value::masks_taken(data)
    } else {
        Vec::new()
    };
    let mut owning: HashSet<u64> = HashSet::default();
    loop {
        // The first call that hands a closure over through a value asks for the owning versions,
        // and each of those is a caller of its own.
        if at == queue.len() {
            handed.retain(|&m| owning.insert(m));
            if handed.is_empty() {
                break;
            }
            let made_now = by_value::owning_versions(data, database, &handed, &mut built);
            handed.clear();
            queue.extend(&made_now);
            made.extend(made_now);
            continue;
        }
        let caller = queue[at];
        at += 1;
        settle_exits(data, caller);
        crate::scopes::call_by_name(data, caller);
        crate::scopes::name_inner_calls(data, caller);
        crate::scopes::name_built_arguments(data, caller);
        for c in lend_kept_deep(data, caller) {
            queue.push(c);
            made.push(c);
        }
        for c in lend_copies(data, caller) {
            queue.push(c);
            made.push(c);
        }
        for c in by_value::hand_over(data, caller, &mut handed) {
            queue.push(c);
            made.push(c);
        }
        for v in hand_over_closures(data, database, caller, &mut built) {
            queue.push(v);
            made.push(v);
        }
        let mut decisions: Vec<Option<Moved>> = Vec::new();
        {
            // The deciding walk only reads `data`, so the caller's body cannot change under
            // it: its definitions are walked once here instead of once per call site that
            // asks `ownership_of` (`decide_copy`), which made the pass quadratic in the
            // statements of one function.  No body changes under it either, so each callee's
            // return class is derived once for the walk (`ownership_memo_scope`) rather than
            // once per call site asking `bracketed_ref_args` or `ownership_of`.
            let _defs = crate::use_analysis::defs_memo_scope(data, caller);
            let _own = crate::use_analysis::ownership_memo_scope(data);
            let function = &data.body(caller).variables;
            let kept = loop_kept(data, caller);
            let cx = SiteCx {
                data,
                caller,
                function,
                loop_kept: &kept,
                mixed: std::cell::OnceCell::new(),
            };
            sites(&cx, data.body(caller).code(), &mut decisions);
        }
        if decisions.iter().all(Option::is_none) {
            continue;
        }
        let mut targets: Vec<Option<(u32, Vec<u16>, usize)>> = Vec::with_capacity(decisions.len());
        for d in decisions {
            targets.push(d.map(|m| {
                let v = *built.entry((m.callee, m.mask, m.copy)).or_insert_with(|| {
                    let v = if m.copy {
                        copy_variant(data, m.callee, m.mask)
                    } else {
                        variant(data, database, m.callee, m.mask)
                    };
                    queue.push(v);
                    made.push(v);
                    v
                });
                (v, m.let_go, m.after)
            }));
        }
        let mut code = std::mem::replace(&mut data.bodies[caller as usize].code, Value::Null);
        let mut k = 0;
        let mut owners: Vec<u16> = Vec::new();
        retarget(data, &mut code, &targets, &mut k, &mut owners);
        // The local's dep on itself was the shared callee's borrowed answer; the moved one
        // answers a store the local owns, as the shared bind's join leaves it once placed.
        let vars = &mut data.bodies[caller as usize].variables;
        for v in owners {
            let tp = vars.tp(v).without_deps();
            vars.set_type(v, tp);
        }
        // Where the walks disagree, a decision lands on another call — of the same arity, a
        // wrong callee nothing reports — so this holds in every build.
        assert_eq!(
            k,
            targets.len(),
            "the variant pass's two walks met another number of sites in {}",
            data.def(caller).name
        );
        data.bodies[caller as usize].code = code;
    }
    made
}

/// Give each call that hands back a closure at an exit of `caller` that exit to itself: an answer
/// held in a local is written where it is given, and a branch is one exit per arm.
fn settle_exits(data: &mut Data, caller: u32) {
    if !is_fn_ref(data.def(caller).returned()) {
        return;
    }
    crate::scopes::fold_held_answer(data, caller);
    let def_body = data.body(caller);
    if crate::scopes::any_exit(&def_body.code, &mut |e| {
        crate::scopes::hands_back(e, &def_body.variables, data)
    }) {
        exit_by_arm(&mut data.bodies[caller as usize].code);
    }
}

/// `@FR-L-CapOwn` — the locals each call at an exit of `caller` may hand over with the closures
/// they hold, by the call's address: the call is the exit's whole value, so nothing reads the
/// local after it, and the local is the closure's one name.
fn given_at_exits(data: &Data, caller: u32) -> HashMap<usize, Vec<u16>> {
    let mut given = HashMap::default();
    let def = data.def(caller);
    let def_body = data.body(caller);
    let vars = &def_body.variables;
    if !is_fn_ref(def.returned()) {
        return given;
    }
    let mut mixed: Option<HashSet<u16>> = None;
    crate::scopes::any_exit(&def_body.code, &mut |e| {
        let mut read: Vec<u16> = Vec::new();
        e.walk(&mut |n| match n {
            Value::Var(v) | Value::CallRef(v, _) | Value::FnRef(_, v, _) => read.push(*v),
            _ => {}
        });
        let sole = |v: u16| {
            is_fn_ref(vars.tp(v))
                && !vars.is_argument(v)
                && read.iter().filter(|&&x| x == v).count() == 1
                && (!fnref_shared(vars, v) || built_argument(data, vars, &def_body.code, v))
                && owns_store(vars, v, true)
        };
        let mut may: Vec<u16> = read.iter().copied().filter(|&v| sole(v)).collect();
        if !may.is_empty() && !crate::keys::witness_move_decline_off() {
            let mixed = mixed.get_or_insert_with(|| {
                crate::scopes::witnessed_mix_locals(&def_body.code, vars, data, caller)
            });
            may.retain(|v| !mixed.contains(v));
        }
        if !may.is_empty() && moved_closures(data, caller, vars, e, &may, &[]).is_some() {
            e.walk(&mut |n| {
                if answers_fn(data, n) {
                    given.insert(std::ptr::from_ref(n) as usize, may.clone());
                }
            });
        }
        false
    });
    given
}

/// `@FR-L-CapOwn` — give every call of `caller` that answers a function value, and is handed a
/// closure nothing else names (`same(made(6))`, `f = made(6); same(f)` at an exit), the moved variant of its callee: the closure is
/// the callee's, which answers it or releases it, and the answer is the caller's own.  On the
/// shared body the answer and the argument's temporary are two names for one closure, and each
/// released it.  Answers the variants built.
fn hand_over_closures(
    data: &mut Data,
    database: &crate::database::Stores,
    caller: u32,
    built: &mut HashMap<(u32, u64, bool), u32>,
) -> Vec<u32> {
    let given = given_at_exits(data, caller);
    let def_body = data.body(caller);
    let mut sites: Vec<(u32, u64)> = Vec::new();
    def_body.code.walk(&mut |n| {
        if answers_fn(data, n)
            && let Value::Call(f, _) = n
        {
            let may = given
                .get(&(std::ptr::from_ref(n) as usize))
                .map_or(&[][..], Vec::as_slice);
            let mask = moved_closures(data, caller, &def_body.variables, n, may, &[]).unwrap_or(0);
            sites.push((*f, mask));
        }
    });
    let mut made = Vec::new();
    if sites.iter().all(|&(_, mask)| mask == 0) {
        return made;
    }
    let targets: Vec<Option<u32>> = sites
        .into_iter()
        .map(|(f, mask)| {
            (mask != 0).then(|| {
                *built.entry((f, mask, false)).or_insert_with(|| {
                    let v = variant(data, database, f, mask);
                    made.push(v);
                    v
                })
            })
        })
        .collect();
    let mut code = std::mem::replace(&mut data.bodies[caller as usize].code, Value::Null);
    let mut temps = Vec::new();
    let mut k = 0;
    name_moved(data, &mut code, &targets, &mut k, &mut temps);
    let def_body = &mut data.bodies[caller as usize];
    def_body.code = code;
    // The temporary a call through the answer is made from was typed a borrow of the argument.
    for t in temps {
        if def_body.variables.is_compiler_generated(t) {
            def_body.variables.clear_skip_free(t);
        }
    }
    made
}

/// Is `n` a call whose declared answer is a function value?
/// `@FR-L-CapOwn`, loft#2929 — `f = made(4); either(c, f)()`: give each call whose answer nothing
/// names, and may be `f`'s closure on one run and one of the callee's on another, a copy of `f`'s
/// (`closure_copy`), where the callee may then own it: the answer is the caller's.  The functions
/// made for it are handed back.
fn lend_copies(data: &mut Data, caller: u32) -> Vec<u32> {
    let mut made = Vec::new();
    if crate::closure_copy::off()
        || crate::env_once!(std::env::var_os("LOFT_NO_CALLED_ARGUMENT_ANSWER").is_some())
        || !data
            .body(caller)
            .code
            .any_node(&mut |n| answers_fn(data, n))
    {
        return made;
    }
    let body = data.body(caller).code.clone();
    let vars = data.body(caller).variables.clone();
    let cx = crate::closure_copy::Caller {
        nr: caller,
        vars: &vars,
        body: &body,
    };
    let mut code = body.clone();
    lend(data, &cx, &mut code, false, &mut made);
    data.bodies[caller as usize].code = code;
    made
}

/// `@FR-L-CapOwn` — `a = nest(f); f()`: the closure `nest` answers holds `f`'s deep, and `f` cannot
/// let its own go there (it is read again, has another name, or is handed twice).  The call is
/// given a copy of `f`'s (`closure_copy`), which the answer owns, and `f` keeps its closure.
/// Answers the functions made for it.
fn lend_kept_deep(data: &mut Data, caller: u32) -> Vec<u32> {
    fn copy(
        data: &mut Data,
        cx: &crate::closure_copy::Caller,
        n: &mut Value,
        wanted: &mut impl Iterator<Item = bool>,
        made: &mut Vec<u32>,
    ) {
        if let Value::Set(_, rhs) = n
            && answers_fn(data, rhs.unspan())
            && wanted.next().unwrap_or(false)
            && let Value::Call(f, args) = rhs.unspan()
        {
            let reach = |d: &Data, g: u32| in_reach(d, cx.nr, g);
            let out = crate::closure_copy::copied_call(data, cx, *f, args, &reach, made);
            if moved_closures(data, cx.nr, cx.vars, &out, &[], &[]).is_some() {
                *rhs.unspan_mut() = out;
            }
        }
        n.for_each_child_mut(&mut |c| copy(data, cx, c, wanted, made));
    }
    let mut made = Vec::new();
    if crate::closure_copy::off() {
        return made;
    }
    let mut wanted: Vec<bool> = Vec::new();
    {
        let def_body = data.body(caller);
        let kept = HashSet::default();
        let cx = SiteCx {
            data,
            caller,
            function: &def_body.variables,
            loop_kept: &kept,
            mixed: std::cell::OnceCell::new(),
        };
        def_body.code.walk(&mut |n| {
            if let Value::Set(u, rhs) = n
                && let Value::Call(f, args) = rhs.unspan()
                && answers_fn(data, rhs.unspan())
            {
                let decided = decide_bound_closure(&cx, *u, *f, args, n, &mut Vec::new());
                wanted.push(decided.is_err_and(|why| why != NOT_DEEP));
            }
        });
    }
    if !wanted.contains(&true) {
        return made;
    }
    let body = data.body(caller).code.clone();
    let vars = data.body(caller).variables.clone();
    let cx = crate::closure_copy::Caller {
        nr: caller,
        vars: &vars,
        body: &body,
    };
    let mut code = body.clone();
    copy(data, &cx, &mut code, &mut wanted.into_iter(), &mut made);
    data.bodies[caller as usize].code = code;
    made
}

/// Lend the copies in `n`; `unnamed_here`: a function value `n` answers goes to no name.
fn lend(
    data: &mut Data,
    cx: &crate::closure_copy::Caller,
    n: &mut Value,
    unnamed_here: bool,
    made: &mut Vec<u32>,
) {
    if unnamed_here
        && answers_fn(data, n)
        && wants_copy(data, cx, n)
        && let Value::Call(f, args) = &*n
    {
        let reach = |d: &Data, g: u32| in_reach(d, cx.nr, g);
        let out = crate::closure_copy::copied_call(data, cx, *f, args, &reach, made);
        if moved_closures(data, cx.nr, cx.vars, &out, &[], &[]).is_some() {
            *n = out;
            return;
        }
    }
    // The answer called at once is bound to the block's own temporary; an argument has no name
    // either.
    let temp = matches!(n, Value::Block(b) if b.name == "fn_call_tmp");
    let here = match n {
        Value::Call(..) | Value::CallRef(..) => true,
        Value::Span(_) => unnamed_here,
        _ => false,
    };
    let mut first = temp;
    n.for_each_child_mut(&mut |c| {
        let mut bound = &mut *c;
        if std::mem::take(&mut first) {
            while let Value::Span(s) = bound {
                bound = &mut s.1;
            }
            if let Value::Set(_, inner) = bound {
                lend(data, cx, inner, true, made);
                return;
            }
        }
        lend(data, cx, c, here, made);
    });
}

/// May `call` answer a closure of its own, and a closure it is handed, with nobody to release the
/// first?
fn wants_copy(data: &Data, cx: &crate::closure_copy::Caller, call: &Value) -> bool {
    let Value::Call(g, args) = call else {
        return false;
    };
    if crate::scopes::released_here(call, cx.vars, data)
        || moved_closures(data, cx.nr, cx.vars, call, &[], &[]).is_some()
    {
        return false;
    }
    let of = crate::closure_copy::gives(data, *g, &mut HashSet::default());
    !of.params.is_empty()
        && (of.own || crate::closure_copy::args_give_own(data, cx.vars, args, &of.params))
}

fn answers_fn(data: &Data, n: &Value) -> bool {
    matches!(n, Value::Call(f, _) if is_fn_ref(data.def(*f).returned()))
}

/// Is `a`, an argument of a call, a closure nothing else names: one a call made for it, one a
/// function value answers, a local's the call may be handed (`given`), or one a call makes in every
/// arm of a branch?  A local in an arm is handed over on some runs only, and the frame lets it go on
/// all of them.
fn unnamed(
    data: &Data,
    caller: u32,
    vars: &Function,
    a: &Value,
    given: &[u16],
    open: &[(u32, u64)],
) -> bool {
    let arm = |v: &Value| unnamed(data, caller, vars, v, &[], open);
    let arms = crate::env_once!(std::env::var_os("LOFT_NO_CALLED_ARGUMENT_ANSWER").is_none());
    match a.unspan() {
        Value::Var(v) => given.contains(v),
        Value::If(_, t, e) => arms && arm(t) && arm(e),
        Value::Block(b) => arms && b.operators.last().is_some_and(arm),
        Value::Call(..) => {
            crate::scopes::released_here(a, vars, data)
                || moved_closures(data, caller, vars, a, given, open).is_some()
        }
        Value::CallRef(..) => crate::scopes::released_here(a, vars, data),
        _ => false,
    }
}

/// The parameters at which `call` hands its callee a closure nothing else names, where the moved
/// body can take them: every other argument carries no function value, so the answer is one of
/// these closures or the callee's own.  `given` are the locals the call may be handed the closure
/// of (`given_at_exits`).  `open` are the callees being asked about above this one: a
/// recursive call is moved exactly if the function it calls can be, which is the question open.
fn moved_closures(
    data: &Data,
    caller: u32,
    vars: &Function,
    call: &Value,
    given: &[u16],
    open: &[(u32, u64)],
) -> Option<u64> {
    let Value::Call(f, args) = call.unspan() else {
        return None;
    };
    if !answers_fn(data, call.unspan()) || !movable_callee(data, caller, *f) {
        return None;
    }
    let attrs = data.def(*f).attributes();
    let mut mask = 0u64;
    for (i, a) in args.iter().enumerate() {
        if !crate::scopes::value_may_carry_fnref(a, vars, data) {
            continue;
        }
        let own = unnamed(data, caller, vars, a, given, open);
        let by_value = attrs
            .get(i)
            .is_some_and(|at| !at.hidden && is_fn_ref(&at.typedef));
        if !own || !by_value || i >= 64 {
            return None;
        }
        mask |= 1u64 << i;
    }
    if open.contains(&(*f, mask)) {
        return Some(mask);
    }
    let mut open = open.to_vec();
    open.push((*f, mask));
    let whole = |i: usize| answers_param_whole_in(data, *f, i, mask, true, &open).is_ok();
    (mask != 0 && (0..64).all(|i| mask & (1u64 << i) == 0 || whole(i))).then_some(mask)
}

/// Name each target in the order [`hand_over_closures`] met its call; `temps` are the locals
/// bound to one.
fn name_moved(
    data: &Data,
    node: &mut Value,
    targets: &[Option<u32>],
    k: &mut usize,
    temps: &mut Vec<u16>,
) {
    if let Value::Set(v, val) = node
        && answers_fn(data, val.unspan())
        && targets[*k].is_some()
    {
        temps.push(*v);
    }
    if answers_fn(data, node)
        && let Value::Call(f, _) = node
    {
        if let Some(t) = targets[*k] {
            *f = t;
        }
        *k += 1;
    }
    node.for_each_child_mut(&mut |c| name_moved(data, c, targets, k, temps));
}

/// The block a bound move places after its statement: the local it handed the callee lets
/// its store go with a null, which releases nothing.  The store records read it as the store
/// handed on, as they read the escape move's (`capture_takeover::ESCAPE_MOVE`).
/// The refusal of a local whose binds mix ownership ([`SiteCx::mixes_ownership`]).
const MIXED: &str = "a bind of the local views other storage (@FR-O-Witness)";
pub(crate) const LET_GO: &str = "bound move let-go";

/// A call that takes a moved variant: the callee, the mask of the parameters moved, and the
/// slots the caller lets go after the statement — none where the local is the one stored back.
struct Moved {
    callee: u32,
    mask: u64,
    let_go: Vec<u16>,
    /// How many statements further they are let go: they are read until there.
    after: usize,
    /// The copy variant (`f@cp<mask>`, [`decide_copy`]) rather than the moved one.
    copy: bool,
}

/// One decision per `Set` node, in the order [`retarget`] meets them: the callee and the mask
/// of the parameter moved, or none.
/// `@FR-R-LoopRecord`'s candidates on the parser's body, before the scope pass declares
/// anything: each record local (`ir_shape::record_candidate`) every mention of which lies
/// inside one outermost loop, minted in place by a record literal (`ir_shape::
/// mint_type_of`) or bound once from a constructor `@FR-R-CtorLiteral` turns into its literal
/// (`ctor_shape::is_constructor`) — the mint the loop's refill keeps.  A record bound from any
/// other call is the callee's to build every pass, and the move stays the cheaper form there.
/// A body that yields or runs `par` keeps nothing.
fn loop_kept(data: &Data, caller: u32) -> HashSet<u16> {
    let def_body = data.body(caller);
    let vars = def_body.variables();
    let body = def_body.code();
    let mut kept = HashSet::default();
    if body.any_node(&mut |n| matches!(n, Value::Yield(_) | Value::Parallel(_))) {
        return kept;
    }
    // Per local, the outermost loop around each of its mentions; `None` for one outside all.
    let mut at: HashMap<u16, Option<usize>> = HashMap::default();
    fn walk(n: &Value, outer: Option<usize>, at: &mut HashMap<u16, Option<usize>>) {
        let n = n.unspan();
        let mention = match n {
            Value::Var(v) | Value::Set(v, _) => Some(*v),
            _ => None,
        };
        if let Some(v) = mention {
            let e = at.entry(v).or_insert(outer);
            if *e != outer {
                *e = None;
            }
        }
        let outer = match n {
            Value::Loop(lp) if outer.is_none() && lp.name != "tail_self" => {
                Some(std::ptr::from_ref(n) as usize)
            }
            _ => outer,
        };
        n.for_each_child(&mut |c| walk(c, outer, at));
    }
    walk(body, None, &mut at);
    // The calls that bind each local, by the definition they call.
    let mut binds: HashMap<u16, Vec<u32>> = HashMap::default();
    body.walk(&mut |n| {
        if let Value::Set(v, rhs) = n
            && let Value::Call(d, _) = rhs.unspan()
        {
            binds.entry(*v).or_default().push(*d);
        }
    });
    for (v, outer) in at {
        if outer.is_none() || crate::ir_shape::record_candidate(data, vars, v).is_none() {
            continue;
        }
        let built = match binds.get(&v).map(Vec::as_slice) {
            Some([d]) => crate::ctor_shape::is_constructor(data, *d),
            Some(_) => false,
            None => crate::ir_shape::mint_type_of(data, caller, v).is_some(),
        };
        if built {
            kept.insert(v);
        }
    }
    kept
}

/// What every site of one caller is decided against.
struct SiteCx<'a> {
    data: &'a Data,
    caller: u32,
    function: &'a Function,
    /// The records a loop of the caller may keep across its passes ([`loop_kept`]).
    loop_kept: &'a HashSet<u16>,
    /// The caller's locals whose binds mix ownership, read once, by the first site that asks
    /// ([`SiteCx::mixes_ownership`]).
    mixed: std::cell::OnceCell<HashSet<u16>>,
}

impl SiteCx<'_> {
    /// `@FR-O-Witness` — some bind of `v` hands it a store of its own and another a view of
    /// other storage, so its store is not always the frame's to hand over: a callee that took
    /// it would free a view (another place's record), or a store the local's witness releases
    /// again.  The move is declined; the shared body's after-call test is right for both.
    fn mixes_ownership(&self, v: u16) -> bool {
        !crate::keys::witness_move_decline_off()
            && self
                .mixed
                .get_or_init(|| {
                    let code = self.data.body(self.caller).code();
                    crate::scopes::witnessed_mix_locals(code, self.function, self.data, self.caller)
                })
                .contains(&v)
    }
}

fn sites(cx: &SiteCx, node: &Value, out: &mut Vec<Option<Moved>>) {
    let (data, caller, function) = (cx.data, cx.caller, cx.function);
    // `@FR-O-Move` — the parser's `return_source` block binds a call's answer and copies it
    // into the buffer it handed that call (re-minted first), having read from the shared
    // callee that the answer is never that buffer (`copy_source_may_be_buffer`).  A variant
    // answers the buffer itself, so the re-mint would drop what it filled: the call there
    // stays shared, whose answer the block copies anyway.
    if let Value::Block(b) = node.unspan()
        && b.name == "return_source"
    {
        let mut n = 0;
        node.walk(&mut |x| n += usize::from(matches!(x, Value::Set(..))));
        out.extend(std::iter::repeat_with(|| None).take(n));
        return;
    }
    if let Value::Set(v, val) = node {
        // A call handed the bound local is a store-back; any other is a bound use.
        let stored_back = matches!(val.unspan(), Value::Call(_, args)
            if args.iter().any(|a| matches!(a.unspan(), Value::Var(x) if x == v)));
        let d = if stored_back || !matches!(val.unspan(), Value::Call(..)) {
            decide(cx, *v, val)
                .map(|(callee, mask)| Moved {
                    callee,
                    mask,
                    let_go: Vec::new(),
                    after: 0,
                    copy: false,
                })
                .or_else(|moved| {
                    // `@FR-R-Rebind` keeps its claim: the local's record as the buffer costs
                    // no store, where the copy would make one.
                    if moved == REBIND_SITE || crate::keys::copy_bracket_off() {
                        return Err(moved);
                    }
                    decide_copy(data, caller, function, Some(*v), val, true).map_err(|copied| {
                        if copied == "not a join" || copied == "not a call" {
                            moved
                        } else {
                            copied
                        }
                    })
                })
        } else {
            decide_bound(cx, *v, val, node).or_else(|moved| {
                decide_copy(data, caller, function, Some(*v), val, false).map_err(|copied| {
                    if copied == "not a join" || is_fn_ref(function.tp(*v)) {
                        moved
                    } else {
                        copied
                    }
                })
            })
        };
        if report()
            && let Value::Call(f, _) = val.unspan()
        {
            let why = match &d {
                Ok(m) if m.copy => "copied",
                Ok(_) => "moved",
                Err(why) => *why,
            };
            if why != "not a call" && why != "not a user function" {
                eprintln!(
                    "moved-variant\t{}\t{}\t{}\t{why}",
                    data.def(caller).name,
                    function.name(*v),
                    data.def(*f).name
                );
            }
        }
        out.push(d.ok());
    }
    if let Value::Call(p, args) = node
        && answers_no_store(data, *p)
        && !crate::keys::copy_bracket_off()
    {
        for a in args {
            if let Value::Call(f, _) = a.unspan() {
                let d = decide_copy(data, caller, function, None, a.unspan(), false);
                if report() && movable_callee(data, caller, *f) {
                    let why = d.as_ref().map_or_else(|w| *w, |_| "copied");
                    eprintln!(
                        "moved-variant\t{}\t(argument of {})\t{}\t{why}",
                        data.def(caller).name,
                        data.def(*p).name,
                        data.def(*f).name
                    );
                }
                out.push(d.ok());
            }
        }
    }
    node.for_each_child(&mut |c| sites(cx, c, out));
}

/// A call or operator whose answer holds no store: a scalar.  A call answer it reads is a
/// temporary the statement frees (`__lift_N`), so no name can keep that answer, and its copy
/// variant changes no caller's reading of what the answer borrows (S6b: the argument site).
/// A record, collection or text answer may be a view of the argument, and the enclosing
/// function's own declared return may name what a tail call answers: neither is such a site.
fn answers_no_store(data: &Data, p: u32) -> bool {
    matches!(
        data.def(p).returned.base(),
        Type::Integer(..)
            | Type::Float
            | Type::Single
            | Type::Boolean
            | Type::Character
            | Type::Void
    )
}

fn retarget(
    data: &Data,
    node: &mut Value,
    targets: &[Option<(u32, Vec<u16>, usize)>],
    k: &mut usize,
    owners: &mut Vec<u16>,
) {
    // `sites` gives a `return_source` block one undecided entry per `Set` and walks no
    // further into it; the walks must meet the same sites in the same order.
    if let Value::Block(b) = node.unspan()
        && b.name == "return_source"
    {
        node.walk(&mut |x| *k += usize::from(matches!(x, Value::Set(..))));
        return;
    }
    if let Value::Set(v, val) = node {
        if let Some(Some((t, ..))) = targets.get(*k) {
            owners.push(*v);
            let mut call = &mut **val;
            while let Value::Span(b) = call {
                call = &mut b.1;
            }
            if let Value::Call(f, _) = call {
                *f = *t;
            }
        }
        *k += 1;
    }
    if let Value::Call(p, args) = node
        && answers_no_store(data, *p)
        && !crate::keys::copy_bracket_off()
    {
        for a in args.iter_mut() {
            if let Value::Call(f, _) = a.unspan_mut() {
                if let Some(Some((t, ..))) = targets.get(*k) {
                    *f = *t;
                }
                *k += 1;
            }
        }
    }
    // A bound move lets its argument go after the statement that made it: a bare null, which
    // releases nothing (`Function::owns_displaced_store`) — the store is the callee's now.
    let list = match node {
        Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    if let Some(list) = list {
        let mut out = Vec::with_capacity(list.len());
        let mut later: Vec<(usize, Vec<u16>)> = Vec::new();
        for (i, mut op) in std::mem::take(list).into_iter().enumerate() {
            let at = *k;
            retarget(data, &mut op, targets, k, owners);
            if let (Value::Set(..), Some(Some((_, g, after)))) = (op.unspan(), targets.get(at)) {
                later.push((i + after, g.clone()));
            }
            out.push(op);
            let let_go: Vec<u16> = later
                .iter()
                .filter(|(due, _)| *due == i)
                .flat_map(|(_, g)| g.iter().copied())
                .collect();
            if !let_go.is_empty() {
                let sets = let_go
                    .iter()
                    .map(|&t| Value::Set(t, Box::new(Value::Null)))
                    .collect();
                out.push(crate::data::v_block(sets, Type::Void, LET_GO));
            }
        }
        *list = out;
        return;
    }
    node.for_each_child_mut(&mut |c| retarget(data, c, targets, k, owners));
}

/// `LOFT_MOVED_VARIANT=report`: one line per bind of a user call, moved or why not.
fn report() -> bool {
    crate::env_once!(std::env::var("LOFT_MOVED_VARIANT").is_ok_and(|v| v == "report"))
}

fn is_null(data: &Data, val: &Value) -> bool {
    match val.unspan() {
        Value::Null => true,
        Value::Call(d, a) => a.is_empty() && data.def(*d).name() == "OpNullRefSentinel",
        _ => false,
    }
}

/// A by-value record parameter or local: a store the frame can own.
fn is_record(tp: &Type) -> bool {
    matches!(tp.base(), Type::Reference(_, _))
}

/// The record type a copy variant copies into its buffer: a by-value record, or a struct-enum,
/// whose value is a record (before the scope pass it is typed as the enum, not its reference).
fn copied_record(tp: &Type) -> Option<u32> {
    match tp.base() {
        Type::Reference(td, _) | Type::Enum(td, true, _) => Some(*td),
        _ => None,
    }
}

/// A fn-ref parameter or local: the closure record it holds is a store the frame can own
/// (`@FR-L-CapOwn`).
fn is_fn_ref(tp: &Type) -> bool {
    matches!(tp.base(), Type::Function(..))
}

/// `v = val` takes the moved variant: `val` is a call to a user function handed `v` once, at a
/// visible by-value record parameter; `v` is a local owning its store; no other argument reads
/// `v` or a view of it; and the callee answers that parameter only as itself
/// ([`answers_param_whole`]).  Everything else stays shared, which is right whatever the call.
const REBIND_SITE: &str = "@FR-R-Rebind's site: the local's record can be the buffer";

fn decide(cx: &SiteCx, v: u16, val: &Value) -> Result<(u32, u64), &'static str> {
    let (data, caller, function) = (cx.data, cx.caller, cx.function);
    let Value::Call(f, args) = val.unspan() else {
        return Err("not a call");
    };
    if !movable_callee(data, caller, *f) {
        return Err("not a user function");
    }
    let fn_ref = is_fn_ref(function.tp(v));
    // The frame's own return buffer promoted onto a named local (`d = step(d, k)` in a
    // builder) is the one argument `@FR-R-Rebind` takes as the buffer
    // (`rebind_place`'s `own_buffer`): its site is left to it, as a local's is below.
    let own_buffer = function.is_argument(v)
        && data
            .def(caller)
            .hidden_return_buffer_attr()
            .is_some_and(|i| function.var(data.def(caller).attributes()[i].var_name()) == v);
    if own_buffer && fills_plain_retbuf(data, function, v, *f) {
        return Err(REBIND_SITE);
    }
    if function.is_argument(v) || !(is_record(function.tp(v)) || fn_ref) {
        return Err("not a record local");
    }
    // `@FR-R-Rebind` takes a dense local handed to a callee that fills an unpromoted
    // `__retbuf`: the local's own record is the buffer, written in place, which costs no store
    // where the move frees one and mints another, and no copy where the copy variant makes
    // one (`d = delete_range(d, …)`).  Its other conditions are read only on the settled IR —
    // the ownership the questions below ask included: on the parser's body a local first bound
    // from a call that may answer its argument still names that argument, and the bind's copy
    // settles it — so every such site is left to it, asked before anything that would decline
    // the site and hand it to the copy variant instead.  A variant is made only where that
    // rewrite cannot take the call (a nullable local, a callee with no such buffer), so no
    // variant is left that nothing calls.
    if !fn_ref && fills_plain_retbuf(data, function, v, *f) {
        return Err(REBIND_SITE);
    }
    // A fn-ref another local of the frame may share (`g = f`, a closure record the frame
    // built) is P5's (`@FR-L-CapKeep`): the move is taken only where `v` is the closure's one name.
    if fn_ref && fnref_shared(function, v) {
        return Err("another name of the frame may hold the closure");
    }
    if !owns_store(function, v, fn_ref) {
        return Err("the local does not own its store");
    }
    if cx.mixes_ownership(v) {
        return Err(MIXED);
    }
    // A fn-ref local handed to such a callee is left as a record local is, once it owns its
    // closure.
    if fills_plain_retbuf(data, function, v, *f) {
        return Err(REBIND_SITE);
    }
    let i = handed_at(data, caller, function, *f, v, args, fn_ref)?;
    answers_param_whole(data, *f, i, fn_ref)?;
    Ok((*f, 1u64 << i))
}

/// `@FR-R-Rebind`'s callee: a dense local `v` handed to `f`, which fills an unpromoted
/// `__retbuf` — the shape whose remaining conditions the rebind reads on the settled IR.
fn fills_plain_retbuf(data: &Data, function: &Function, v: u16, f: u32) -> bool {
    let attrs = data.def(f).attributes();
    !function.tp(v).peel_optional().1
        && data
            .def(f)
            .hidden_return_buffer_attr()
            .is_some_and(|b| attrs[b].label() == "__retbuf")
}

/// An owner, read as the emitted bind will read it (`Function::owns_its_binding`): its deps
/// name no other variable.  A dep on `v` itself is the shared callee's return borrowing its own
/// argument, which the scope pass drops; it names no store but `v`'s.  A fn-ref's
/// callee-frame note (`Deps::callee_frame_seen`, the `0x8000` bit) says the closure was minted
/// in the callee: an owner's note, naming no variable of this frame.
fn owns_store(function: &Function, v: u16, fn_ref: bool) -> bool {
    function
        .tp(v)
        .depend()
        .iter()
        .all(|&d| d == v || (fn_ref && d & 0x8000 != 0))
        && !function.is_skip_free(v)
        && !function.is_captured(v)
        && !function.rebind_keeps_displaced(v)
}

/// The one parameter of the call `args` handed `v`, where moving `v`'s store into it cannot be
/// observed: `v` is handed once, at a visible by-value parameter of its kind; no other argument
/// reads `v` or a view of it; and the call's buffer reaches the callee empty.
fn handed_at(
    data: &Data,
    caller: u32,
    function: &Function,
    f: u32,
    v: u16,
    args: &[Value],
    fn_ref: bool,
) -> Result<usize, &'static str> {
    let attrs = data.def(f).attributes();
    let mut at = None;
    for (i, a) in args.iter().enumerate() {
        if matches!(a.unspan(), Value::Var(x) if *x == v) {
            let Some(attr) = attrs.get(i) else {
                return Err("an argument past the parameters");
            };
            let kind = if fn_ref {
                is_fn_ref(&attr.typedef)
            } else {
                is_record(&attr.typedef)
            };
            if at.is_some() || attr.hidden || !kind || i >= 64 {
                return Err("handed twice, or not at a by-value record parameter");
            }
            at = Some(i);
        }
    }
    let Some(i) = at else {
        return Err("the call is not handed the local");
    };
    let others = Value::Insert(
        args.iter()
            .enumerate()
            .filter(|&(j, _)| j != i)
            .map(|(_, a)| a.clone())
            .collect(),
    );
    if others.reads_var(v)
        || crate::bind_lowering::rhs_reads_a_view_of(data, caller, function, &others, v)
    {
        return Err("another argument reaches the store");
    }
    // The moved answer is the parameter or a store minted into the buffer, and the caller
    // adopts it, so the buffer must reach the callee empty: a caller that makes it live (a
    // pooled mint) would keep a store no exit answered.
    for (j, a) in args.iter().enumerate() {
        if let Value::Var(b) = a.unspan()
            && attrs.get(j).is_some_and(|at| at.hidden)
            && data.body(caller).code().any_node(&mut |n| {
                !matches!(n, Value::Set(x, val) if x == b && is_null(data, val))
                    && crate::use_analysis::writes_slot_here(n, *b, data, false)
            })
        {
            return Err("the call's buffer is made live");
        }
    }
    Ok(i)
}

/// `@PLN239` P4 S5 — `u = f(t)`, the author's statement binding a call to a local that is not
/// its argument, takes the moved variant where nothing can tell: `t` owns its store, is handed
/// once, and is not read after the statement on any path ([`crate::spent::read_after_move`]),
/// so the callee may free it or hand it up as the answer; the caller then lets `t` go and binds
/// the answer as a store it owns, with no run-time test of whether the answer is `t`'s
/// (`OpBindOrCopy`).  Declined: a type that owns a droppable, whose hook the callee's exit
/// would run before the caller's later statements (`@FR-H-Drop`: at `t`'s block end); a view of
/// `t` held by another local; and the store-back's own refusals.
fn decide_bound(cx: &SiteCx, u: u16, val: &Value, at: &Value) -> Result<Moved, &'static str> {
    let (data, caller, function) = (cx.data, cx.caller, cx.function);
    if crate::keys::bound_move_off() {
        return Err("LOFT_NO_BOUND_MOVE");
    }
    let Value::Call(f, args) = val.unspan() else {
        return Err("not a call");
    };
    if function.is_argument(u) || function.is_compiler_generated(u) {
        return Err("not an author's local");
    }
    if !in_reach(data, caller, *f) {
        return Err("the callee's body is in another unit");
    }
    if is_fn_ref(data.def(*f).returned()) {
        return decide_bound_closure(cx, u, *f, args, at, &mut Vec::new());
    }
    let mut handed = args.iter().filter_map(|a| match a.unspan() {
        Value::Var(t)
            if *t != u
                && !function.is_argument(*t)
                && !function.is_compiler_generated(*t)
                && is_record(function.tp(*t)) =>
        {
            Some(*t)
        }
        _ => None,
    });
    let (Some(t), None) = (handed.next(), handed.next()) else {
        return Err("no one record local handed");
    };
    if !owns_store(function, t, false) {
        return Err("the local does not own its store");
    }
    if cx.mixes_ownership(t) {
        return Err(MIXED);
    }
    // `@FR-R-LoopRecord` keeps a record a loop declares afresh on every pass, minted once and
    // refilled: the moved parameter would own it from the call on and free it, so every pass
    // mints the record and its vectors again — more than the join's test the move removes
    // (`forms_upto`'s `cf = form_canon(ef)`).  A variant takes a site only where it costs less
    // than what it displaces, and whether the loop keeps the record is read only on the settled
    // IR, so every candidate is left to it.
    if cx.loop_kept.contains(&t) {
        return Err("a record the loop may keep across its passes");
    }
    if data.type_owns_droppable_anywhere(function.tp(t).base()) {
        return Err("the store owns a droppable: its hook runs at the local's end");
    }
    if (0..function.count()).any(|w| w != t && w != u && function.tp(w).depend().contains(&t)) {
        return Err("another local views the store");
    }
    let i = handed_at(data, caller, function, *f, t, args, false)?;
    answers_param_whole(data, *f, i, false)?;
    match crate::spent::read_after_move(data, caller, at, t) {
        Some(false) => Ok(Moved {
            callee: *f,
            mask: 1u64 << i,
            let_go: holders(data, caller, function, t, at),
            after: 0,
            copy: false,
        }),
        Some(true) => Err("the local is read after the call"),
        None => Err("not a statement of its own"),
    }
}

/// `@FR-L-CapOwn` — `u = nest(t)`, where the closure `nest` answers holds `t`'s two or more
/// closures deep (`fn nest(f) { wrap(wrap(f)) }`): no name of this frame reaches the one made over
/// `t`'s directly, so `t`'s end cannot ask who keeps it.  The callee takes it instead, and the
/// answer owns the whole chain.  Declined where `t` is read after the call.
/// `LOFT_NO_NESTED_CLOSURE_MOVE=1` leaves the shared body.
fn decide_bound_closure(
    cx: &SiteCx,
    u: u16,
    f: u32,
    args: &[Value],
    at: &Value,
    open: &mut Vec<u16>,
) -> Result<Moved, &'static str> {
    let (data, caller, function) = (cx.data, cx.caller, cx.function);
    if crate::env_once!(crate::keys::env_set("LOFT_NO_NESTED_CLOSURE_MOVE")) {
        return Err(NOT_DEEP);
    }
    // `b = wrap(t); a = nest(b)`: where `b` moves on, `t`'s closure goes with it.
    let kept_deep = moves_on(data, caller, u);
    let mut handed: Vec<u16> = Vec::new();
    for (i, a) in args.iter().enumerate() {
        if let Value::Var(t) = a.unspan()
            && *t != u
            && !function.is_argument(*t)
            && is_fn_ref(function.tp(*t))
            && (kept_deep || crate::closure_depth::buried(data, f, i))
        {
            handed.push(*t);
        }
    }
    if handed.is_empty() {
        return Err(NOT_DEEP);
    }
    let mut at_params = 0u64;
    let mut after = 0;
    for &t in &handed {
        let another_name = (0..function.count())
            .any(|w| w != t && is_fn_ref(function.tp(w)) && function.tp(w).depend().contains(&t));
        // `f = fn() { … }`: the closure is in the record local the build fills, which leaves with it.
        let own_build = function
            .tp(t)
            .depend()
            .iter()
            .all(|&d| d == t || d & 0x8000 != 0 || function.label(d).starts_with("___clos_"));
        if !own_build
            || function.is_skip_free(t)
            || function.is_captured(t)
            || function.rebind_keeps_displaced(t)
            || another_name
            || !crate::scopes::leaves_with(data, function, data.body(caller).code(), t)
                && !takes_over_each(cx, t, open)
        {
            return Err("the local is not the closure's one name");
        }
        if cx.mixes_ownership(t) {
            return Err(MIXED);
        }
        let i = handed_at(data, caller, function, f, t, args, true)?;
        at_params |= 1u64 << i;
        match crate::spent::read_after_move(data, caller, at, t) {
            Some(false) => {}
            // `a = nest(f); f()`: the answer owns the closure, and `f` calls it until its last read.
            Some(true) if crate::closure_depth::kept_by_each_exit(data, f, i, &mut Vec::new()) => {
                after = after.max(
                    called_until(data.body(caller).code(), at, t, u)
                        .ok_or("the closure is read after the call")?,
                );
            }
            Some(true) => return Err("the closure is read after the call"),
            None => return Err("not a statement of its own"),
        }
    }
    let call = Value::Call(f, args.to_vec());
    let mask = moved_closures(data, caller, function, &call, &handed, &[])
        .filter(|mask| mask & at_params == at_params)
        .ok_or("the moved body cannot take the closure")?;
    Ok(Moved {
        callee: f,
        mask,
        let_go: handed,
        after,
        copy: false,
    })
}

/// How many statements after `at` (`u = nest(t)`), in its own list, the last read of `t` is, where
/// `u` keeps what `t` holds until there: nothing in between binds `u` or `t`, hands either on or
/// leaves the list, and no run of the list reads a `t` it did not bind.
fn called_until(code: &Value, at: &Value, t: u16, u: u16) -> Option<usize> {
    let mut found = None;
    let mut mentions = 0;
    let names_t = |n: &Value| {
        let mut count = 0usize;
        n.walk(&mut |x| {
            count += usize::from(match x {
                Value::Var(v)
                | Value::CallRef(v, _)
                | Value::FnRef(_, v, _)
                | Value::FnRefDnr(v) => *v == t,
                Value::Set(v, _) => *v == t,
                _ => false,
            });
        });
        count
    };
    code.walk(&mut |n| {
        let ops = match n.unspan() {
            Value::Block(b) | Value::Loop(b) => &b.operators,
            Value::Insert(ops) => ops,
            _ => return,
        };
        let Some(here) = ops.iter().position(|op| std::ptr::eq(op.unspan(), at)) else {
            return;
        };
        let first = ops.iter().position(|op| names_t(op) > 0);
        let binds_first = first.is_some_and(|i| {
            i < here
                && matches!(ops[i].unspan(), Value::Set(v, rhs)
            if *v == t && !rhs.reads_var(t))
        });
        let last = ops.iter().rposition(|op| names_t(op) > 0);
        let stays = |op: &Value| {
            !op.any_node(&mut |x| match x {
                Value::Set(v, _) | Value::Var(v) | Value::FnRef(_, v, _) | Value::FnRefDnr(v) => {
                    *v == t || *v == u
                }
                Value::Return(_) | Value::Break(_) | Value::Continue(_) | Value::Yield(_) => true,
                _ => false,
            })
        };
        if binds_first
            && let Some(last) = last
            && ops[here + 1..=last].iter().all(stays)
        {
            mentions = ops.iter().map(names_t).sum();
            found = Some(last - here);
        }
    });
    found.filter(|_| mentions == names_t(code))
}

/// The answer holds no closure of a local more than one deep: the shared body serves.
const NOT_DEEP: &str = "no closure local handed that the answer holds deep";

/// `b = wrap(f); a = nest(b)`: is every closure `t` is bound to a call's, one that takes over what it
/// is handed?  `open` are the locals being asked about: one met again is not known to.
fn takes_over_each(cx: &SiteCx, t: u16, open: &mut Vec<u16>) -> bool {
    if open.contains(&t) {
        return false;
    }
    open.push(t);
    let mut each = true;
    cx.data.body(cx.caller).code().walk(&mut |n| {
        if each
            && let Value::Set(x, rhs) = n
            && *x == t
            && !matches!(rhs.unspan(), Value::Null)
        {
            each = match rhs.unspan() {
                Value::Call(g, args) if answers_fn(cx.data, rhs.unspan()) => {
                    !args
                        .iter()
                        .any(|a| crate::scopes::value_may_carry_fnref(a, cx.function, cx.data))
                        || decide_bound_closure(cx, t, *g, args, n, open).is_ok()
                }
                _ => false,
            };
        }
    });
    open.pop();
    each
}

/// Is the closure local `u` handed to a call that keeps it deep, itself or by a name that a call
/// made over it?
fn moves_on(data: &Data, caller: u32, u: u16) -> bool {
    let mut names = vec![u];
    let mut at = 0;
    let mut found = false;
    while at < names.len() && !found {
        let from = names[at];
        at += 1;
        data.body(caller).code().walk(&mut |n| {
            if let Value::Set(b, rhs) = n
                && let Value::Call(g, args) = rhs.unspan()
                && is_fn_ref(data.def(*g).returned())
                && let Some(i) = args
                    .iter()
                    .position(|a| matches!(a.unspan(), Value::Var(x) if *x == from))
            {
                found |= crate::closure_depth::buried(data, *g, i);
                if !names.contains(b) {
                    names.push(*b);
                }
            }
        });
    }
    found
}

/// Every slot of `caller` that holds the store `t` hands a moved variant at `at`: `t` itself,
/// and the hidden return buffer of the call whose binding of `t` reaches `at` — the last
/// `t = f(…, __ref_N)` before it in its statement list or an enclosing one.  In a loop that
/// buffer keeps the store across the passes (`OpClear` on the next pass, one free after the
/// loop); the store leaves with the move, so the buffer lets it go too, and the next pass
/// mints afresh.  Out of a loop the local adopts the buffer's store and nothing reads the
/// buffer again, so its null changes nothing.  Only the reaching binding's buffer: before the
/// scope pass every binding of a reused name is one variable, and another binding's buffer
/// may still own a live store.
fn holders(data: &Data, caller: u32, function: &Function, t: u16, at: &Value) -> Vec<u16> {
    let mut out = vec![t];
    if let Reach::Met(Some(b)) =
        reaching_buffer(data, function, data.body(caller).code(), t, at, None)
    {
        out.push(b);
    }
    out
}

/// What [`reaching_buffer`] found under one node.
enum Reach {
    /// The node does not hold `at`.
    Outside,
    /// `at` is in the node, reached by the binding with this call buffer (none: no binding of
    /// `t` with one before it).
    Met(Option<u16>),
}

/// The buffer of the binding of `t` that reaches `at` inside `node`, entered with `cur`.
fn reaching_buffer(
    data: &Data,
    function: &Function,
    node: &Value,
    t: u16,
    at: &Value,
    cur: Option<u16>,
) -> Reach {
    let is_at = |n: &Value| std::ptr::eq(n, at) || std::ptr::eq(n.unspan(), at);
    if is_at(node) {
        return Reach::Met(cur);
    }
    let contains = |n: &Value| n.any_node(&mut |m| is_at(m));
    let list = match node.unspan() {
        Value::Block(bl) | Value::Loop(bl) => Some(&bl.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    if let Some(list) = list {
        let mut cur = cur;
        for op in list {
            if contains(op) {
                return reaching_buffer(data, function, op, t, at, cur);
            }
            if let Value::Set(w, rhs) = op.unspan()
                && *w == t
            {
                cur = buffer_of(data, function, rhs);
            }
        }
        return Reach::Outside;
    }
    let mut found = Reach::Outside;
    node.for_each_child(&mut |c| {
        if matches!(found, Reach::Outside) && contains(c) {
            found = reaching_buffer(data, function, c, t, at, cur);
        }
    });
    found
}

/// The compiler buffer a call is handed as its hidden return buffer.
fn buffer_of(data: &Data, function: &Function, rhs: &Value) -> Option<u16> {
    if let Value::Call(g, args) = rhs.unspan()
        && (*g as usize) < data.definitions.len()
        && let Some(i) = data.def(*g).hidden_return_buffer_attr()
        && let Some(Value::Var(b)) = args.get(i).map(Value::unspan)
        && function.is_compiler_generated(*b)
    {
        return Some(*b);
    }
    None
}

/// `u = f(…)` takes the copy variant (S5b): the call is a run-time JOIN — the callee answers
/// one visible record parameter on some exits and a store of its own on the others
/// (`Own::Join`, the shape `bind_lowering::join_base` lowers to `OpBindOrCopy`) — and it
/// answers that parameter only as itself ([`answers_param_whole`]).  The copy the join made
/// at run time on the exits answering the parameter is made by those exits instead, so the
/// caller adopts plainly and nothing is copied that was not before.  A call that always
/// answers the parameter is a plain borrow, which a copy would only cost; it stays shared.
fn decide_copy(
    data: &Data,
    caller: u32,
    function: &Function,
    v: Option<u16>,
    val: &Value,
    stored_back: bool,
) -> Result<Moved, &'static str> {
    let Value::Call(f, _) = val.unspan() else {
        return Err("not a call");
    };
    // `@FR-B-OutOfLine` — a borrow its bind never frees (the out-of-line write's
    // `_written_back_N`, which S4's store body answers in the host's store) is bound as it is,
    // never joined: a copy there would only cost.
    if v.is_some_and(|v| function.is_skip_free(v)) {
        return Err("a borrow the bind never frees");
    }
    if !movable_callee(data, caller, *f) {
        return Err("not a user function");
    }
    // A fn-ref answer is no parameter's copy, and its deps carry callee-frame notes (a
    // closure's captures) that `returns_borrowed_view`, read by the ownership questions below,
    // refuses: those deps live only on a `Type::Function` return.
    if matches!(data.def(*f).returned.base(), Type::Function(..)) {
        return Err("the answer is a fn-ref");
    }
    // A join (S5b), and any bind whose copy still keeps the arguments from its source-free
    // (S6b): the callee answers an argument on some exits and a store of its own on others.
    let own = crate::use_analysis::ownership_of(data, caller, val);
    let joined = matches!(own, Own::Join { .. });
    let bracketed = !crate::keys::copy_bracket_off()
        && !crate::use_analysis::bracketed_ref_args(data, caller, val).is_empty();
    if !joined && !bracketed {
        return Err("not a join");
    }
    // The wider shapes — a struct-enum answer, a parameter answered in an arm — are taken
    // where the bind would keep a protect bracket: the bracket is a count written through the
    // heap that no C compiler can drop, where the caller's guard over the buffer is a compare
    // it folds.  A first bind joining on ONE base lowers to the run-time join
    // (`bind_lowering::first_arm`'s `CallJoin`), which carries no bracket: a variant there only
    // adds a copy into a buffer minted per call.  A stored-back rebind, a temporary, or a join
    // on several bases (`base == u16::MAX`, bound by a copy) keeps the bracket, so it is taken
    // (p4-design.md § S6b, timed on `--ship`).
    let join_on_one = matches!(own, Own::Join { base } if base != u16::MAX);
    let relax = bracketed && (stored_back || v.is_none() || !join_on_one);
    if crate::keys::copy_variant_off() {
        return Err("LOFT_NO_COPY_VARIANT");
    }
    let def = data.def(*f);
    if retbuf_var(data, *f).is_none() {
        return Err("the callee has no return buffer");
    }
    // `@FR-O-Move`: `copy_body` writes the exit of a record answer alone.  A vector or keyed
    // answer viewing the parameter (`return t.xs`) would leave uncopied from a variant whose
    // return names no parameter, and the caller would release the parameter's store.
    if copied_record(def.returned()).is_none() {
        return Err("the answer is not a record");
    }
    let attrs = def.attributes();
    let named: Vec<usize> = def
        .returned()
        .depend()
        .into_iter()
        .filter(|&d| d != u16::MAX && attrs.get(usize::from(d)).is_some_and(|a| !a.hidden))
        .map(usize::from)
        .collect();
    if named.is_empty() || (named.len() > 1 && (!joined || crate::keys::copy_bracket_off())) {
        return Err("the return names no one parameter");
    }
    let mut mask = 0u64;
    for &i in &named {
        if i >= 64
            || copied_record(&attrs[i].typedef).is_none()
            || (!relax && matches!(attrs[i].typedef.base(), Type::Enum(..)))
        {
            return Err("the answered parameter is not a record");
        }
        mask |= 1u64 << i;
    }
    // An exit answering a parameter in an arm of a value `if` copies it there.  Where no
    // bracket goes with it, that copy only moves the join's into the callee and leaves the
    // caller a test over its buffer (a null arm answers no buffer), so it is taken only where
    // it removes a bracket.
    for &i in &named {
        answers_params_whole(data, *f, i, mask, false).or_else(|e| {
            if relax {
                answers_params_whole(data, *f, i, mask, true)
            } else {
                Err(e)
            }
        })?;
    }
    Ok(Moved {
        callee: *f,
        mask,
        let_go: Vec::new(),
        after: 0,
        copy: true,
    })
}

/// Build `f`'s copy variant for the parameters in `mask`: the same body, except that each exit
/// answering one of them as itself answers a copy of it in the return buffer — the exit the
/// parser writes for a returned view (`materialized_view_return`), under a test of the
/// parameter (a dense parameter may hold null, `@FR-N-Store`, and the copy of nothing would be
/// an empty record).  The return no longer names the parameters: every exit answers the buffer
/// or a store the callee made.
fn copy_variant(data: &mut Data, f: u32, mask: u64) -> u32 {
    let name = format!("{}@cp{mask}", data.def(f).name);
    let v = data.add_ir_twin(
        f,
        crate::twins::Assumption::Copied(mask),
        &name,
        "a parameter answered by a copy (@PLN239 P4 S5)",
    );
    copy_body(data, v, mask, f);
    v
}

/// Rewrite `v`'s body so each exit answering a parameter in `mask` as itself answers a copy
/// of it in the return buffer, and its return names those parameters no more.
fn copy_body(data: &mut Data, v: u32, mask: u64, of: u32) {
    let w = retbuf_var(data, v).expect("a copy body answers in its return buffer");
    let masked = masked_params(data, v, mask);
    // `@FR-O-Move`: a struct-enum answer is a record too, so an exit answering a view of a
    // copied parameter (`return c.shape`) is copied as a record answer's is; left as it was,
    // that exit answered the parameter's store while the return no longer named it.
    let ret = copied_record(&data.def(v).returned).map(|td| (td, data.def(td).known_type()));
    let (views, joins, masked) = if crate::keys::copy_bracket_off() {
        (Vec::new(), Vec::new(), Vec::new())
    } else {
        let (views, joins) = copy_locals(
            data,
            &data.body(v).variables,
            &data.body(v).code,
            &masked,
            Some(w),
        );
        (views, joins, masked)
    };
    let ops = CopyOps {
        copy: data.def_nr("OpCopyRecord"),
        db: data.def_nr("OpDatabase"),
        is_null: data.def_nr("OpRefIsNull"),
        sentinel: data.def_nr("OpNullRefSentinel"),
        has_rec: data.def_nr("OpConvBoolFromRef"),
        dense: !matches!(data.def(v).returned, Type::Optional(_)),
        proj: [
            "OpGetField",
            "OpGetVector",
            "OpGetVectorNullable",
            "OpVectorRef",
            "OpVectorRefNullable",
        ]
        .iter()
        .map(|n| data.def_nr(n))
        .collect(),
        views,
        masked,
        ret,
        buffer: w,
        calls: borrowing_calls(data, v),
        chain: Vec::new(),
    };
    let mut ops = ops;
    if !ops.masked.is_empty() {
        ops.chain = chain_targets(data, v, of, &ops.calls, !ops.dense);
    }
    let mut params = Vec::new();
    {
        let def = data.def(v);
        let def_body = data.body(v);
        for (i, a) in def.attributes.iter().enumerate().take(64) {
            if mask & (1u64 << i) == 0 {
                continue;
            }
            let p = def_body.variables.var(a.var_name());
            if let Some(td) = copied_record(def_body.variables.tp(p)) {
                params.push((p, td, data.def(td).known_type()));
            }
        }
    }
    let def = &mut data.definitions[v as usize];
    let def_body = &mut data.bodies[v as usize];
    let returned = def.returned.clone();
    let kept: Vec<u16> = returned
        .depend()
        .into_iter()
        .filter(|&d| d == u16::MAX || d >= 64 || mask & (1u64 << d) == 0)
        .collect();
    let new_returned = returned.with_deps(&crate::data::Deps::attrs(kept));
    let mut code = std::mem::replace(&mut def_body.code, Value::Null);
    copy_returns(&mut code, &params, w, &ops);
    for &j in &joins {
        copy_joins(&mut code, j, &params, w, &ops);
        // The buffer itself, once each bind of it is a copy, views nothing.
        let tp = if j == w {
            def_body.variables.tp(j).without_deps()
        } else {
            def_body
                .variables
                .tp(j)
                .with_deps(&crate::data::Deps::frame1(w))
        };
        def_body.variables.set_type(j, tp);
    }
    if let Value::Block(bl) = &mut code {
        if bl.result == returned {
            bl.result = new_returned.clone();
        }
        if let Some(last) = bl.operators.last_mut() {
            copy_leaf(last, &params, w, &ops);
        }
    }
    for &(p, _, _) in &params {
        if def.returned_ref_param != u16::MAX
            && def_body
                .variables
                .var(def.attributes[usize::from(def.returned_ref_param)].var_name())
                == p
        {
            def.returned_ref_param = u16::MAX;
        }
    }
    def_body.code = code;
    def.returned = new_returned;
}

/// `@PLN239` P4 S7 — give each value body the parser named (`Parser::fn_value_def`) its
/// origin's body, every exit that answered a parameter answering a copy of it in the return
/// buffer instead (P4 S5's copy body).  A call through a function value then gets an answer
/// its caller owns.  A body whose exits cannot all be copied keeps its origin's body
/// unchanged, as the function value called before; `LOFT_VALUE_BODY=report` names each body
/// and its answer.  A lambda is copied the same way in its own body.  Runs on the parser's
/// final bodies, before any rewrite of the scope pass.
pub fn fill_value_bodies(data: &mut Data) {
    let report = crate::env_once!(std::env::var("LOFT_VALUE_BODY").is_ok_and(|v| v == "report"));
    for (t, of) in std::mem::take(&mut data.value_bodies) {
        if data.body(t).variables.done {
            continue;
        }
        if answers_a_vector(data, t) && !crate::parser::vector_value_body_off() {
            vector_forwarder(data, t, of);
            if report {
                eprintln!("value body {}: forwards a vector", data.def(of).name);
            }
            continue;
        }
        if data.body(of).variables.done {
            record_forwarder(data, t, of);
            if report {
                eprintln!("value body {}: forwards a record", data.def(of).name);
            }
            continue;
        }
        fill_record_value_body(data, t, of);
    }
    // A lambda is only ever called through a value, so its own body is its value body.
    let lambdas: Vec<u32> = (0..data.definitions())
        .filter(|&d| {
            let def = data.def(d);
            let def_body = data.body(d);
            matches!(def.def_type, crate::data::DefType::Function)
                && !def_body.variables.done
                && def.name.starts_with("n___lambda")
                && !crate::env_once!(std::env::var_os("LOFT_NO_VALUE_BODY").is_some())
        })
        .collect();
    for d in lambdas {
        if answers_a_vector(data, d)
            && returns_a_parameter(data, d)
            && !crate::parser::vector_value_body_off()
        {
            let name = format!("{}@vo", data.def(d).name);
            let origin = data.add_ir_twin(
                d,
                crate::twins::Assumption::Variant("value origin"),
                &name,
                "a lambda answering a vector its parameter may hold (@PLN239 P4 S7)",
            );
            vector_forwarder(data, d, origin);
            if report {
                eprintln!("value body {}: forwards a vector", data.def(d).name);
            }
            continue;
        }
        let mask = value_mask(data, d);
        if let Ok(mask) = mask {
            copy_body(data, d, mask, d);
        }
        if report
            && !matches!(
                mask,
                Err("the return names no parameter" | "no return buffer")
            )
        {
            eprintln!(
                "value body {}: {}",
                data.def(d).name,
                mask.map_or_else(|e| format!("kept, {e}"), |m| format!("copies @cp{m}"))
            );
        }
    }
}

/// Does `d` answer a part of a parameter, by a view every exit of its body could copy instead?
pub(crate) fn answers_a_part(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    let def_body = data.body(d);
    !def.returned_ref
        && def.type_params.is_empty()
        && !matches!(def_body.code, Value::Null)
        && copied_record(&def.returned).is_some()
        && returns_a_parameter(data, d)
        && retbuf_var(data, d).is_some()
}

/// Let each of `functions` answer a copy in its return buffer, in its own body
/// ([`crate::answer_copies`]).  One whose exits cannot all be copied keeps its body, and so does
/// one that hands on what such a one answers: each counts on the others
/// ([`Data::copied_answers`]).
pub(crate) fn copy_in_place(data: &mut Data, functions: &[u32]) {
    let report = crate::env_once!(std::env::var("LOFT_VALUE_BODY").is_ok_and(|v| v == "report"));
    data.copied_answers = functions.iter().copied().collect();
    let masks = loop {
        let mut masks: Vec<(u32, u64)> = Vec::new();
        for &d in functions {
            if !data.copied_answers.contains(&d) {
                continue;
            }
            match value_mask(data, d) {
                Ok(mask) => masks.push((d, mask)),
                Err(why) => {
                    if report {
                        eprintln!("answer before a release {}: kept, {why}", data.def(d).name);
                    }
                }
            }
        }
        if masks.len() == data.copied_answers.len() {
            break masks;
        }
        data.copied_answers = masks.iter().map(|&(d, _)| d).collect();
    };
    for (d, mask) in masks {
        if report {
            eprintln!(
                "answer copied before a release {}: @cp{mask}",
                data.def(d).name
            );
        }
        copy_body(data, d, mask, d);
    }
}

/// Give value body `t` its origin `of`'s body, each exit answering a parameter copying it
/// ([`copy_body`]).
fn fill_record_value_body(data: &mut Data, t: u32, of: u32) {
    data.refill_ir_twin(
        of,
        t,
        crate::twins::Assumption::Variant("value body"),
        "a function value answers in its return buffer (@PLN239 P4 S7)",
    );
    let mask = value_mask(data, t);
    if let Ok(mask) = mask {
        copy_body(data, t, mask, of);
    }
    if crate::env_once!(std::env::var("LOFT_VALUE_BODY").is_ok_and(|v| v == "report")) {
        eprintln!(
            "value body {}: {}",
            data.def(of).name,
            mask.map_or_else(|e| format!("kept, {e}"), |m| format!("copies @cp{m}"))
        );
    }
}

/// Does `f` answer a vector in a return buffer of its own?
fn answers_a_vector(data: &Data, f: u32) -> bool {
    matches!(data.def(f).returned().base(), Type::Vector(..)) && retbuf_var(data, f).is_some()
}

/// Does `f`'s return name a parameter its caller hands it (not a hidden buffer)?
fn returns_a_parameter(data: &Data, f: u32) -> bool {
    let def = data.def(f);
    def.returned().depend().iter().any(|&d| {
        d != u16::MAX
            && def
                .attributes
                .get(usize::from(d))
                .is_some_and(|a| !a.hidden)
    })
}

/// `@FR-O-Opaque`, `@PLN239` P4 S7 — the body of a function value whose VECTOR answer may be a
/// parameter's store: it calls `callee` with a buffer of its own, copies the answer into its
/// return buffer and answers that, so a call through the value always answers the buffer its
/// caller made.  `callee` never sees the return buffer, so the copy never reads the store it
/// writes; the own buffer is a local the scope pass frees whichever store the answer was.
/// Nothing is decided at run time: one copy per call, on the values whose answer may borrow.
fn vector_forwarder(data: &mut Data, f: u32, callee: u32) {
    let clear = data.def_nr("OpClearVector");
    let append = data.def_nr("OpAppendVector");
    let Some(w) = retbuf_var(data, f) else {
        return;
    };
    let def = &mut data.definitions[f as usize];
    let def_body = &mut data.bodies[f as usize];
    let Some(buf) = def.hidden_return_buffer_attr() else {
        return;
    };
    let scope = match &def_body.code {
        Value::Block(bl) => bl.scope,
        _ => u16::MAX,
    };
    let tp = def_body.variables.tp(w).without_deps();
    let own = def_body.variables.add_unique("vown", &tp, scope);
    let args: Vec<Value> = (0..def.attributes.len())
        .map(|i| {
            if i == buf {
                Value::Var(own)
            } else {
                Value::Var(def_body.variables.var(def.attributes[i].var_name()))
            }
        })
        .collect();
    let returned = def.returned.with_deps(&crate::data::Deps::attrs(vec![
        u16::try_from(buf).unwrap_or(u16::MAX),
    ]));
    def_body.code = crate::data::v_block(
        vec![
            crate::data::v_set(own, Value::Null),
            Value::Call(clear, vec![Value::Var(w)]),
            Value::Call(
                append,
                vec![Value::Var(w), Value::Call(callee, args), Value::Int(0)],
            ),
            Value::Return(Box::new(Value::Var(w))),
        ],
        // The body's result names the buffer by its VARIABLE; the return, by its attribute.
        returned.with_deps(&crate::data::Deps::frame1(w)),
        "vector_value_body",
    );
    def.returned = returned;
}

/// The value body of a function another load compiled, which answers a record: `f` calls
/// `callee` with a buffer of its own and copies the answer into the return buffer, as
/// [`vector_forwarder`] does for a vector (`@FR-O-Opaque`, `@FR-F-Return`).  Its header says that
/// the answer may be a parameter's, and nothing of its body is read.
fn record_forwarder(data: &mut Data, f: u32, callee: u32) {
    let Some(w) = retbuf_var(data, f) else {
        return;
    };
    let Some(td) = copied_record(&data.def(f).returned) else {
        return;
    };
    let Some(buf) = data.def(f).hidden_return_buffer_attr() else {
        return;
    };
    let kt = Value::Int(i32::from(data.def(td).known_type()));
    let dense = !matches!(data.def(f).returned, Type::Optional(_));
    let op = |name: &str| data.def_nr(name);
    let (copy, db, is_null, sentinel, has_rec) = (
        op("OpCopyRecord"),
        op("OpDatabase"),
        op("OpRefIsNull"),
        op("OpNullRefSentinel"),
        op("OpConvBoolFromRef"),
    );
    let def = &mut data.definitions[f as usize];
    let def_body = &mut data.bodies[f as usize];
    let scope = match &def_body.code {
        Value::Block(bl) => bl.scope,
        _ => u16::MAX,
    };
    let tp = def_body.variables.tp(w).without_deps();
    let own = def_body.variables.add_unique("vown", &tp, scope);
    let args: Vec<Value> = (0..def.attributes.len())
        .map(|i| {
            if i == buf {
                Value::Var(own)
            } else {
                Value::Var(def_body.variables.var(def.attributes[i].var_name()))
            }
        })
        .collect();
    let call = Value::Call(callee, args);
    let present = crate::data::v_if(
        Value::Call(is_null, vec![Value::Var(w)]),
        Value::Boolean(false),
        Value::Call(has_rec, vec![Value::Var(w)]),
    );
    let mint = crate::data::v_if(
        present,
        Value::Null,
        Value::Call(db, vec![Value::Var(w), kt.clone()]),
    );
    let mut ls = vec![crate::data::v_set(own, Value::Null)];
    let answer = if dense {
        ls.push(mint);
        ls.push(Value::Call(copy, vec![call, Value::Var(w), kt]));
        Value::Var(w)
    } else {
        let given: Vec<u16> = def
            .attributes
            .iter()
            .filter(|a| !a.hidden)
            .map(|a| def_body.variables.var(a.var_name()))
            .chain([own])
            .collect();
        let view = tp.with_deps(&crate::data::Deps::frame(given));
        let r = def_body.variables.add_unique("vans", &view, scope);
        ls.push(crate::data::v_set(r, call));
        crate::data::v_if(
            Value::Call(is_null, vec![Value::Var(r)]),
            Value::Call(sentinel, Vec::new()),
            crate::data::v_block(
                vec![
                    mint,
                    Value::Call(copy, vec![Value::Var(r), Value::Var(w), kt]),
                    Value::Var(w),
                ],
                Type::Reference(td, crate::data::Deps::frame1(w)),
                "materialized_view_return",
            ),
        )
    };
    ls.push(Value::Return(Box::new(answer)));
    let returned = def.returned.with_deps(&crate::data::Deps::attrs(vec![
        u16::try_from(buf).unwrap_or(u16::MAX),
    ]));
    def_body.code = crate::data::v_block(
        ls,
        returned.with_deps(&crate::data::Deps::frame1(w)),
        "record_value_body",
    );
    def.returned = returned;
}

/// The parameters `f`'s return names, as the mask of a copy body that copies every exit
/// answering one of them — or why such a body cannot be made.
fn value_mask(data: &Data, f: u32) -> Result<u64, &'static str> {
    if crate::keys::copy_variant_off() {
        return Err("LOFT_NO_COPY_VARIANT");
    }
    if retbuf_var(data, f).is_none() {
        return Err("no return buffer");
    }
    let attrs = data.def(f).attributes();
    // A record answer names a collection parameter only through a read of it (`v[0]`,
    // `q.items[i]`): each such exit is a projection the copy places, and any other leaf rooted
    // there is refused by `answers_params_whole`.  So the parameter need not be a record when
    // the answer is (`LOFT_NO_ELEMENT_VALUE_BODY=1` asks it of the parameter again).
    let answers_record = copied_record(&data.def(f).returned).is_some()
        && !crate::env_once!(std::env::var_os("LOFT_NO_ELEMENT_VALUE_BODY").is_some());
    let mut mask = 0u64;
    for d in data.def(f).returned().depend() {
        if d == u16::MAX || attrs.get(usize::from(d)).is_none_or(|a| a.hidden) {
            continue;
        }
        if d >= 64 || (copied_record(&attrs[usize::from(d)].typedef).is_none() && !answers_record) {
            return Err("the answered parameter is not a record");
        }
        mask |= 1u64 << d;
    }
    if mask == 0 {
        return Err("the return names no parameter");
    }
    for i in 0..64 {
        if mask & (1u64 << i) != 0 {
            answers_params_whole(data, f, i, mask, true)?;
        }
    }
    Ok(mask)
}

/// The answers a function value's body hands back in a store of the caller's (`@FR-O-Opaque`):
/// a record, an enum whose variants hold fields, and a vector (unless its value bodies are
/// off).  [`value_call_answers_owned`] tells the caller it owns such an answer, and
/// `Parser::value_body` makes the body that answers it — one list, read by both.  A `τ?` answer
/// is asked as its `τ`: the null travels in the same store shape (`@FR-N-Shape`).
pub(crate) fn answers_a_store(answer: &Type) -> bool {
    match answer.base() {
        Type::Reference(..) | Type::Enum(_, true, _) => true,
        Type::Vector(..) => !crate::parser::vector_value_body_off(),
        _ => false,
    }
}

/// `@PLN239` P4 S7 — does `d_nr` answer a record the caller owns rather than a parameter it
/// borrows, though its type says it borrows one?  A value body (`Parser::fn_value_def`) and a
/// lambda answering a record into its return buffer do: [`fill_value_bodies`] copies each exit
/// that answered a parameter (`@FR-O-Opaque`).  `Parser::fn_value_return` publishes such a
/// value's type with no parameter named, and a `par` queue adopts such a worker's answer.
pub(crate) fn answers_a_copy(data: &Data, d_nr: u32) -> bool {
    let def = data.def(d_nr);
    if crate::env_once!(std::env::var_os("LOFT_NO_VALUE_BODY").is_some()) {
        return false;
    }
    def.synthetic() == Some("value_body")
        || def.name.starts_with("n___lambda")
            && def.hidden_return_buffer_attr().is_some()
            && answers_a_store(def.returned())
}

/// `@FR-O-Opaque` — is the record worker `d` answers the queue's own?  The parser calls a
/// worker's value body wherever its answer borrows an argument (the element it was handed, a
/// context argument), and that body copies the answer into a store of its own
/// (`answers_a_copy`).  Any other worker answers a store the queue owns unless
/// its type names an argument it was handed — a worker with no value body (one an earlier
/// load compiled, or under `LOFT_NO_VALUE_BODY=1`), whose answer the caller's store holds.  A
/// dep on a hidden buffer names no argument.
pub(crate) fn worker_answers_its_own(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    answers_a_copy(data, d)
        || def
            .returned()
            .depend()
            .into_iter()
            .all(|a| def.attributes.get(a as usize).is_none_or(|at| at.hidden))
}

/// `@FR-C-Adopt`, loft#3048 — the type of record the rows of a `par` queue over worker `d` are
/// packed as: each worker copies every result it made into ONE store of its own and hands that
/// over, so the rows of a loop are not bounded by the numbers of the store table.  `None` where
/// the queue does not own the results ([`worker_answers_its_own`]), and where a result can hold
/// a stored reference: the store that names must come over too, so such a loop hands over a
/// store per row.  A vector's is the record its store's root is, `main_vector<T>`.  Off with
/// `LOFT_NO_PAR_PACK=1`.
pub(crate) fn par_packed_type(
    data: &Data,
    stores: &crate::database::Stores,
    d: u32,
) -> Option<u16> {
    if !worker_answers_its_own(data, d)
        || crate::env_once!(std::env::var_os("LOFT_NO_PAR_PACK").is_some())
    {
        return None;
    }
    let def = data.def(d);
    let tp = match def.returned().base() {
        Type::Reference(r, _) | Type::Enum(r, true, _) => data.def(*r).known_type(),
        Type::Vector(elm, _) => data.owned_vector_type(elm, def.source),
        _ => return None,
    };
    (tp != u16::MAX
        && stores.enum_parent_size(tp) > 0
        && !stores.reaches_reference(tp, &mut Vec::new()))
    .then_some(tp)
}

/// `@FR-O-Opaque`, `@PLN239` P4 S7 — does a call through a value of function type `tp` answer a
/// store its caller owns, whichever function the value holds?  A record or a vector answer of a
/// non-place, non-keyed function type does: every function made a value answers one
/// ([`fill_value_bodies`]: its copy body, or its own body where no exit borrows).  Off with
/// `LOFT_NO_UNRESOLVED_VALUE_CALL_FRESH=1`, or with the value bodies it rests on.
pub(crate) fn value_call_answers_owned(tp: &Type) -> bool {
    let Type::Function(_, ret, _, consts) = tp.base() else {
        return false;
    };
    let answer = ret.peel_optional().0;
    !consts.ret_ref()
        && answers_a_store(answer)
        && !crate::parser::vectors::is_keyed(answer)
        && !crate::env_once!(std::env::var_os("LOFT_NO_VALUE_BODY").is_some())
        && !crate::env_once!(std::env::var_os("LOFT_NO_UNRESOLVED_VALUE_CALL_FRESH").is_some())
}

/// The variable of `f`'s hidden return buffer, when it has one.
fn retbuf_var(data: &Data, f: u32) -> Option<u16> {
    let def = data.def(f);
    let def_body = data.body(f);
    let attr = def.hidden_return_buffer_attr()?;
    let v = def_body.variables.var(def.attributes[attr].var_name());
    (v != u16::MAX).then_some(v)
}

/// The operators a copied exit is written with.
struct CopyOps {
    copy: u32,
    db: u32,
    is_null: u32,
    sentinel: u32,
    has_rec: u32,
    /// The answer is not optional: no exit answers null, so a copied leaf is never null.
    dense: bool,
    /// The projection operators, read through to a leaf's root.
    proj: Vec<u32>,
    /// The locals typed as a view of a copied parameter.
    views: Vec<u16>,
    /// The copied parameters' variables (S6b: a projection of one is copied too).
    masked: Vec<u16>,
    /// The answer's record: its definition and known type.
    ret: Option<(u32, u16)>,
    /// The return buffer: an exit answering it answers the copy already.
    buffer: u16,
    /// The calls whose answer may be a borrow ([`copies_call_leaf`]): such a leaf is copied
    /// into the buffer.
    calls: Vec<u32>,
    /// On an optional answer, each borrowing call's value body (`g` → `__vb_g`, or this body for
    /// a call to its origin): the leaf calls it with this body's buffer ([`chain_targets`]).
    chain: Vec<(u32, (u32, u16))>,
}

impl CopyOps {
    /// The statement that leaves the buffer `w` naming a live record.  S5b's form drops the
    /// caller's buffer and mints one per call (`w = null; OpDatabase(w)`); with S6b's copy
    /// on, the literal's guarded mint (`if present null else OpDatabase(w)`) reuses a buffer the
    /// caller made live, so the caller's identity guard has one answer
    /// (`live_buffer::answers_live_buffer`).  A live buffer arrives cleared
    /// (`@FR-H-ClearRelease`), as a literal written into it expects.
    fn mint(&self, w: u16, kt: &Value) -> Vec<Value> {
        let db = Value::Call(self.db, vec![Value::Var(w), kt.clone()]);
        if self.masked.is_empty() {
            return vec![crate::data::v_set(w, Value::Null), db];
        }
        let present = crate::data::v_if(
            Value::Call(self.is_null, vec![Value::Var(w)]),
            Value::Boolean(false),
            Value::Call(self.has_rec, vec![Value::Var(w)]),
        );
        vec![crate::data::v_if(present, Value::Null, db)]
    }

    /// The copy of `leaf` into the buffer, behind a null test unless the answer is dense (S6b:
    /// then every exit answers the buffer, as `answers_live_buffer` asks).
    fn guard_null(&self, leaf: Value, copy: Value) -> Value {
        if self.dense && !self.masked.is_empty() {
            return copy;
        }
        crate::data::v_if(
            Value::Call(self.is_null, vec![leaf]),
            Value::Call(self.sentinel, Vec::new()),
            copy,
        )
    }

    /// The root of a projection chain under `v`, or `v`'s own variable.
    fn root(&self, v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(x) => Some(*x),
            Value::Call(op, args) if self.proj.contains(op) => self.root(args.first()?),
            _ => None,
        }
    }
}

/// Every `return x` of the body: its leaves that answer a copied parameter answer the copy.
fn copy_returns(node: &mut Value, params: &[(u16, u32, u16)], w: u16, ops: &CopyOps) {
    if let Value::Return(x) = node {
        copy_leaf(x, params, w, ops);
    }
    node.for_each_child_mut(&mut |c| copy_returns(c, params, w, ops));
}

/// The binds of join local `j` ([`join_locals`]): each arm's leaf is copied into `w`.
fn copy_joins(node: &mut Value, j: u16, params: &[(u16, u32, u16)], w: u16, ops: &CopyOps) {
    if let Value::Set(x, val) = node
        && *x == j
    {
        copy_leaf(val, params, w, ops);
        if j == w {
            // A bind of the buffer itself: the copy already wrote the buffer, so the bind is
            // the copy, and the buffer's slot is never rebound to the store it holds.
            let val = std::mem::replace(val.as_mut(), Value::Null);
            *node = unbind_buffer(val, w);
        }
        return;
    }
    node.for_each_child_mut(&mut |c| copy_joins(c, j, params, w, ops));
}

/// A bind `w = val` of the buffer whose leaves [`copy_leaf`] copied: each copied leaf (the
/// `materialized_view_return` block) stays as the statement that wrote `w`, and any other leaf
/// (a null answer) is still bound to `w`.
fn unbind_buffer(val: Value, w: u16) -> Value {
    match val {
        Value::Span(mut b) => {
            let inner = std::mem::replace(&mut b.1, Value::Null);
            b.1 = unbind_buffer(inner, w);
            Value::Span(b)
        }
        Value::If(c, t, e) => Value::If(
            c,
            Box::new(unbind_buffer(*t, w)),
            Box::new(unbind_buffer(*e, w)),
        ),
        Value::Block(mut bl) if bl.name == "materialized_view_return" => {
            if matches!(bl.operators.last(), Some(Value::Var(x)) if *x == w) {
                bl.operators.pop();
            }
            bl.result = Type::Void;
            Value::Block(bl)
        }
        other => crate::data::v_set(w, other),
    }
}

/// The leaves of an answer, through the arms and blocks that pass a value up: a leaf that is a
/// copied parameter becomes its copy in the buffer `w`.  A `return` inside is its own exit
/// ([`copy_returns`]); any other leaf answers no parameter ([`answers_param_whole`] said so).
fn copy_leaf(node: &mut Value, params: &[(u16, u32, u16)], w: u16, ops: &CopyOps) {
    match node {
        Value::Span(b) => copy_leaf(&mut b.1, params, w, ops),
        Value::If(_, t, f) => {
            copy_leaf(t, params, w, ops);
            copy_leaf(f, params, w, ops);
        }
        Value::Block(bl) => {
            if let Some(last) = bl.operators.last_mut() {
                copy_leaf(last, params, w, ops);
            }
            // `@FR-N-Shape`: a nullable answer (`S?`) names the parameter as its base does.
            if let Type::Reference(_, d) = bl.result.base()
                && params.iter().any(|&(p, _, _)| d.contains(&p))
            {
                bl.result = bl.result.with_deps(&crate::data::Deps::frame1(w));
            }
        }
        Value::Insert(xs) => {
            if let Some(last) = xs.last_mut() {
                copy_leaf(last, params, w, ops);
            }
        }
        Value::Var(x) if *x == ops.buffer => {}
        Value::Var(p) if params.iter().any(|(q, _, _)| q == p) => {
            let Some(&(p, td, kt)) = params.iter().find(|(q, _, _)| q == p) else {
                return;
            };
            let kt = Value::Int(i32::from(kt));
            let mut ls = ops.mint(w, &kt);
            ls.push(Value::Call(
                ops.copy,
                vec![Value::Var(p), Value::Var(w), kt],
            ));
            ls.push(Value::Var(w));
            let copy = crate::data::v_block(
                ls,
                Type::Reference(td, crate::data::Deps::frame1(w)),
                "materialized_view_return",
            );
            *node = ops.guard_null(Value::Var(p), copy);
        }
        // S6b: a view of a copied parameter — a projection rooted in one, or a local typed
        // as one — is copied into the buffer as the parameter is.  A projection is a pure
        // read, so the null test and the copy read it twice.
        _ if ops
            .root(node)
            .is_some_and(|r| ops.masked.contains(&r) || ops.views.contains(&r)) =>
        {
            let Some((td, kt)) = ops.ret else {
                return;
            };
            let leaf = std::mem::replace(node, Value::Null);
            let kt = Value::Int(i32::from(kt));
            let mut ls = ops.mint(w, &kt);
            ls.push(Value::Call(ops.copy, vec![leaf.clone(), Value::Var(w), kt]));
            ls.push(Value::Var(w));
            let copy = crate::data::v_block(
                ls,
                Type::Reference(td, crate::data::Deps::frame1(w)),
                "materialized_view_return",
            );
            *node = ops.guard_null(leaf, copy);
        }
        // A call that may answer a borrow (`@FR-O-Opaque`): a self call, and any call on an
        // optional answer, goes to the callee's value body with this buffer, which answers the
        // buffer or null, so nothing is copied or bound and a self call stays a tail call;
        // another call on a dense answer has its answer copied into the buffer, read once.
        Value::Call(g, args)
            if ops.calls.contains(g)
                && !args
                    .iter()
                    .any(|a| matches!(a.unspan(), Value::Var(x) if *x == w)) =>
        {
            if let Some(&(_, (target, at))) = ops.chain.iter().find(|(c, _)| c == g) {
                let mut args = std::mem::take(args);
                args[usize::from(at)] = Value::Var(w);
                *node = Value::Call(target, args);
                return;
            }
            if !ops.dense {
                return;
            }
            let Some((td, kt)) = ops.ret else {
                return;
            };
            let leaf = std::mem::replace(node, Value::Null);
            let kt = Value::Int(i32::from(kt));
            let mut ls = ops.mint(w, &kt);
            ls.push(Value::Call(ops.copy, vec![leaf, Value::Var(w), kt]));
            ls.push(Value::Var(w));
            *node = crate::data::v_block(
                ls,
                Type::Reference(td, crate::data::Deps::frame1(w)),
                "materialized_view_return",
            );
        }
        _ => {}
    }
}

/// A function of this compilation with a body of its own that a variant can copy: not native,
/// not an operator, not a template, a closure body, a place-returning function or a variant.
/// And one [`in_reach`] of `caller`.
pub(crate) fn movable_callee(data: &Data, caller: u32, f: u32) -> bool {
    copied_callee(data, caller, f, &[])
}

/// [`movable_callee`] of a function called through a value: a closure's own body too.
fn owned_callee(data: &Data, f: u32) -> bool {
    let def = data.def(f);
    let def_body = data.body(f);
    movable_callee(data, f, f)
        || def.name.starts_with("n___lambda")
            && def.closure_record != u32::MAX
            && !def_body.variables.done
            && !matches!(def_body.code, Value::Null)
            && def.type_params.is_empty()
            && !def.returned_ref
}

/// [`movable_callee`], or a twin of one whose every suffix is one of `twins` and a number.
/// A version for a member of a linked group (`@of…`) is read from the text, and is no twin.
pub(crate) fn copied_callee(data: &Data, caller: u32, f: u32, twins: &[&str]) -> bool {
    let def = data.def(f);
    let def_body = data.body(f);
    let known = |s: &str| {
        twins
            .iter()
            .any(|t| s.trim_end_matches(|c: char| c.is_ascii_digit()) == *t)
    };
    in_reach(data, caller, f)
        && matches!(def.def_type, DefType::Function)
        && !def_body.variables.done
        && !matches!(def_body.code, Value::Null)
        && def.rust.is_empty()
        && def.native.is_empty()
        && !def.is_operator()
        && def.type_params.is_empty()
        && def.closure_record == u32::MAX
        && !def.returned_ref
        && def
            .name
            .split('@')
            .skip(1)
            .all(|s| s.starts_with("of") || known(s))
        && !def_body
            .code
            .any_node(&mut |n| matches!(n, Value::Yield(_)))
}

/// Can `caller` take a variant of `f`?  Always, but in a per-file build only one of its own
/// file or of the standard library: a variant is written beside its callee's body, and a
/// callee of another file has its body in a unit compiled apart, which a call from here must
/// not change (@PLN249 B16).
pub(crate) fn in_reach(data: &Data, caller: u32, f: u32) -> bool {
    let def = data.def(f);
    !data.per_file || def.is_stdlib() || def.position.file == data.def(caller).position.file
}

/// Does every exit of `f` answer parameter `i` as itself, or a value that does not borrow it?
/// Then the moved body hands the store up whole or frees it whole, and never frees a store its
/// answer views.  The return's deps may name `i` and hidden buffers, never another visible
/// parameter: a variant answering the caller's other argument would change what the caller
/// binds.  A leaf the ownership oracle cannot place answers no.
fn answers_param_whole(data: &Data, f: u32, i: usize, fn_ref: bool) -> Result<(), &'static str> {
    answers_param_whole_in(data, f, i, 1u64 << i.min(63), fn_ref, &[])
}

/// [`answers_param_whole`] for parameter `i` of a copy variant copying every parameter in
/// `mask`: the return may also name the others in the mask, whose exits copy them too.
fn answers_params_whole(
    data: &Data,
    f: u32,
    i: usize,
    mask: u64,
    arms: bool,
) -> Result<(), &'static str> {
    // `@FR-O-Move` — the parser's `return_source` exit re-mints the buffer and copies a call's
    // answer into it.  In a variant the buffer is the caller's, possibly live: the re-mint
    // drops the store the caller made, so that exit answers another store.
    if data
        .body(f)
        .code
        .any_node(&mut |n| matches!(n, Value::Block(b) if b.name == "return_source"))
    {
        return Err("an exit copies a call's answer into a re-made buffer");
    }
    if crate::keys::copy_bracket_off() {
        return answers_param_whole_in(data, f, i, mask, false, &[]);
    }
    let def = data.def(f);
    let def_body = data.body(f);
    let attrs = def.attributes();
    if def.returned().depend().iter().any(|&d| {
        d != u16::MAX
            && (d >= 64 || mask & (1u64 << d) == 0)
            && !attrs.get(usize::from(d)).is_some_and(|a| a.hidden)
    }) {
        return Err("the return may answer another parameter");
    }
    let masked = masked_params(data, f, mask);
    let p = def_body.variables.var(attrs[i].var_name());
    // A call through a function value counts as a write of every slot, but it reaches only
    // the slots a closure captured (`@FR-L-CapWrite`): a parameter none captured is not
    // written that way.
    let uncaptured = !def_body.variables.is_captured(p);
    if def_body.code.any_node(&mut |n| {
        !(uncaptured && matches!(n, Value::CallRef(..)))
            && crate::use_analysis::writes_slot_here(n, p, data, false)
    }) {
        return Err("the callee writes the parameter's slot");
    }
    let (views, joins) = copy_locals(
        data,
        &def_body.variables,
        &def_body.code,
        &masked,
        retbuf_var(data, f),
    );
    let leaves = Leaves {
        masked: &masked,
        views: &views,
        joins: &joins,
        arms,
    };
    let ok_leaf = |x: &Value| copy_leaf_answers(data, f, &leaves, x, true);
    let mut ok = true;
    def_body.code.walk(&mut |n| {
        if let Value::Return(x) = n {
            ok = ok && ok_leaf(x);
        }
    });
    let tail = match def_body.code.unspan() {
        Value::Block(bl) => bl.result == Type::Void || bl.operators.last().is_none_or(ok_leaf),
        _ => true,
    };
    if ok && tail {
        Ok(())
    } else {
        Err("an exit answers a value the copy cannot place")
    }
}

/// The variables of `f`'s parameters in `mask`.
fn masked_params(data: &Data, f: u32, mask: u64) -> Vec<u16> {
    let def = data.def(f);
    let def_body = data.body(f);
    (0..def.attributes.len().min(64))
        .filter(|&i| mask & (1u64 << i) != 0)
        .map(|i| def_body.variables.var(def.attributes[i].var_name()))
        .collect()
}

/// The locals typed as a view of a masked parameter (`_ncr_1` under `h.ds[i]!`): no bind copies
/// into a local with deps, so its value is a projection of the parameter.  A local bound from a
/// value `if` is not one: the scope pass delivers each arm through a join temporary that copies
/// already (`___ret_join_1` over `__lift_1 = a`), so copied into the buffer it would be twice.
/// An `if` with a null arm is no join but a null-guarded read of one place (an enum element
/// read with `!`: null where the tag is 0, else the element), and a view like any other.
fn view_locals(data: &Data, vars: &Function, code: &Value, masked: &[u16]) -> Vec<u16> {
    (0..vars.count())
        .filter(|&v| !masked.contains(&v) && !vars.is_argument(v))
        .filter(|&v| {
            let deps = vars.tp(v).depend();
            !deps.is_empty() && deps.iter().all(|d| masked.contains(d))
        })
        .filter(|&v| {
            !code.any_node(&mut |n| {
                matches!(n, Value::Set(x, val) if *x == v
                    && matches!(last_value(val), Value::If(_, t, f)
                        if !is_null(data, t) && !is_null(data, f)))
            })
        })
        .collect()
}

/// The view and join locals a copy body copies through, for the masked parameters `masked`.
/// A return buffer the body BINDS (`e = p[0]; e`, a slice pattern's element bound in it: the
/// parser names the buffer after the returned local) is one more of each: every bind of it is
/// copied in place ([`copy_joins`]), so it answers the copy, and a join over it is a join over
/// the copied parameters.
fn copy_locals(
    data: &Data,
    vars: &Function,
    code: &Value,
    masked: &[u16],
    buffer: Option<u16>,
) -> (Vec<u16>, Vec<u16>) {
    let bound = buffer.filter(|&w| {
        !crate::env_once!(std::env::var_os("LOFT_NO_BOUND_BUFFER_COPY").is_some())
            && code.any_node(&mut |n| matches!(n, Value::Set(x, _) if *x == w))
    });
    let mut over = masked.to_vec();
    over.extend(bound);
    let mut views = view_locals(data, vars, code, masked);
    let mut joins = join_locals(vars, code, &over);
    views.extend(bound);
    joins.extend(bound);
    (views, joins)
}

/// The compiler's join locals over masked parameters (`___ret_join_1 = if c { a } else { b }`,
/// then answered): bound from a value `if` whose arms answer the parameters, and read only as
/// an exit.  The copy variant copies each arm into the buffer ([`copy_joins`]) and the local
/// answers the buffer, so the scope pass needs no join temporary that copies an arm.
fn join_locals(vars: &Function, code: &Value, masked: &[u16]) -> Vec<u16> {
    let is_j = |x: &Value, j: u16| matches!(last_value(x), Value::Var(y) if *y == j);
    let exits = |j: u16| {
        let mut n = 0usize;
        code.any_node(&mut |node| {
            if let Value::Return(x) = node
                && is_j(x, j)
            {
                n += 1;
            }
            false
        });
        if let Value::Block(bl) = code.unspan()
            && bl.operators.last().is_some_and(|l| is_j(l, j))
        {
            n += 1;
        }
        n
    };
    let reads = |j: u16| {
        let mut n = 0usize;
        code.any_node(&mut |node| {
            if matches!(node, Value::Var(y) if *y == j) {
                n += 1;
            }
            false
        });
        n
    };
    (0..vars.count())
        .filter(|&v| !masked.contains(&v) && !vars.is_argument(v) && vars.is_compiler_generated(v))
        .filter(|&v| {
            let deps = vars.tp(v).depend();
            !deps.is_empty() && deps.iter().all(|d| masked.contains(d))
        })
        .filter(|&v| {
            code.any_node(&mut |n| {
                matches!(n, Value::Set(x, val) if *x == v
                    && matches!(last_value(val), Value::If(..)))
            })
        })
        .filter(|&v| {
            let e = exits(v);
            e > 0 && e == reads(v)
        })
        .collect()
}

/// Does every value bound to join local `j` answer something the copy can place: each arm of
/// its value `if` a whole leaf ([`copy_leaf_answers`]), the arms copied in place.
fn join_answers(data: &Data, f: u32, masked: &[u16], views: &[u16], j: u16) -> bool {
    fn arms(data: &Data, f: u32, masked: &[u16], views: &[u16], val: &Value) -> bool {
        match last_value(val) {
            Value::If(_, t, e) => {
                arms(data, f, masked, views, t) && arms(data, f, masked, views, e)
            }
            leaf => {
                let leaves = Leaves {
                    masked,
                    views,
                    joins: &[],
                    arms: false,
                };
                copy_leaf_answers(data, f, &leaves, leaf, true)
            }
        }
    }
    let mut ok = true;
    data.body(f).code.walk(&mut |n| {
        if let Value::Set(x, val) = n
            && *x == j
        {
            ok = ok && arms(data, f, masked, views, val);
        }
    });
    ok
}

/// The root variable of a projection chain (`p.f[i].g`), or of a plain variable.
fn projection_root(data: &Data, v: &Value) -> Option<u16> {
    match v.unspan() {
        Value::Var(x) => Some(*x),
        Value::Call(op, args) if is_projection(data, *op) => projection_root(data, args.first()?),
        _ => None,
    }
}

fn is_projection(data: &Data, op: u32) -> bool {
    (op as usize) < data.definitions.len()
        && matches!(
            data.def(op).name(),
            "OpGetField"
                | "OpGetVector"
                | "OpGetVectorNullable"
                | "OpVectorRef"
                | "OpVectorRefNullable"
        )
}

/// The locals a copy variant's exit is read against: the masked parameters, the views of them,
/// the join locals, and whether a parameter answered in an arm of a value `if` is copied there
/// (`arms`).
struct Leaves<'a> {
    masked: &'a [u16],
    views: &'a [u16],
    joins: &'a [u16],
    arms: bool,
}

/// A leaf of a copy variant's exit the copy can answer for: a masked parameter or a view of
/// one (copied into the buffer, [`copy_leaf`]), null, or a store the callee makes — a call only
/// where neither the return type nor the oracle lets its callee answer a borrow (a self call
/// may answer an argument the oracle reads as owned).  `whole`, as [`leaf_answers`] has it.  A
/// parameter answered in an arm of a value `if` is copied in that arm where `leaves.arms` says
/// so; otherwise it is delivered through a join temporary that copies already, so the variant
/// would copy twice, and such an exit stays shared.
fn copy_leaf_answers(data: &Data, f: u32, leaves: &Leaves, val: &Value, whole: bool) -> bool {
    let Leaves {
        masked,
        views,
        joins,
        arms,
    } = *leaves;
    let leaf = |l: &Value, whole: bool| copy_leaf_answers(data, f, leaves, l, whole);
    match val.unspan() {
        Value::Null | Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
        Value::If(_, t, e) => leaf(t, whole && arms) && leaf(e, whole && arms),
        Value::Block(bl) => bl.operators.last().is_none_or(|l| leaf(l, whole)),
        Value::Insert(ops) => ops.last().is_none_or(|l| leaf(l, whole)),
        Value::Var(j) if joins.contains(j) => whole && join_answers(data, f, masked, views, *j),
        _ if projection_root(data, val)
            .is_some_and(|r| masked.contains(&r) || views.contains(&r)) =>
        {
            whole
        }
        Value::Call(g, args) if !is_projection(data, *g) && data.loft_defined(*g) => {
            *g != f && !crate::use_analysis::may_return_a_borrow(data, *g)
                || whole && copies_call_leaf(data, f, *g, args)
        }
        // A call through a function value answers a store this body owns (S7's premise).
        Value::CallRef(fv, _) => value_call_answers_owned(data.body(f).variables.tp(*fv)),
        _ => match crate::use_analysis::ownership_of(data, f, val) {
            Own::Owned => true,
            Own::Borrowed { base } | Own::Join { base } => {
                let vars = &data.body(f).variables;
                base != u16::MAX
                    && !masked.contains(&base)
                    && !views.contains(&base)
                    && !vars.tp(base).depend().iter().any(|d| masked.contains(d))
            }
            Own::Unknown => false,
        },
    }
}

/// `@FR-O-Opaque`, @PLN239 P4 S7 — can a call that may answer a borrow (a self call, or a callee
/// answering an argument) be an exit of `f`'s copy body?  Its answer is copied into the return
/// buffer where it is answered ([`copy_leaf`]), reading the call once; a self call, and any
/// call on an optional answer, goes to the callee's value body with the buffer instead
/// ([`chain_targets`]), which keeps a self call in tail position.  Only in a value body (a
/// `__vb_…` body or a lambda's own): a copy variant keeps its exits.  Not where the call is
/// handed the return buffer itself, whose copy would read the store it writes.
/// `LOFT_NO_CALL_LEAF_COPY=1` keeps such a body.
fn copies_call_leaf(data: &Data, f: u32, g: u32, args: &[Value]) -> bool {
    let w = retbuf_var(data, f);
    let name = &data.def(f).name;
    (name.starts_with("__vb_")
        || name.starts_with("n___lambda")
        || data.copied_answers.contains(&f) && data.copied_answers.contains(&g))
        && !data.def(f).is_copied_body()
        && copied_record(&data.def(f).returned).is_some()
        && (!matches!(data.def(f).returned, Type::Optional(_)) || chainable(data, g))
        // (A callee that answers in the buffer it is handed reads nothing the copy writes.)
        && (data.copied_answers.contains(&g)
            || !args
                .iter()
                .any(|a| matches!(a.unspan(), Value::Var(x) if Some(*x) == w)))
        && !crate::env_once!(std::env::var_os("LOFT_NO_CALL_LEAF_COPY").is_some())
}

/// Can a call to `g` go to a value body of `g`'s, one answering in the buffer it is handed?  A
/// record answer in a return buffer, from a function of this load with a body of its own: the
/// parser's terms for a value body (`place_values::value_body`).
fn chainable(data: &Data, g: u32) -> bool {
    let def = data.def(g);
    let def_body = data.body(g);
    def.hidden_return_buffer_attr().is_some()
        && copied_record(def.returned()).is_some()
        && !def_body.variables.done
        && !def.name.starts_with("n___lambda")
        && def.closure_record() == u32::MAX
        && !def.returned_ref
        && def.type_params.is_empty()
        && !def
            .attributes
            .iter()
            .any(|a| matches!(a.typedef.base(), Type::RefVar(_)))
        && !crate::env_once!(std::env::var_os("LOFT_NO_VALUE_BODY").is_some())
}

/// For each call in `calls` of copy body `v` (origin `of`), the value body that call goes to and
/// the position of its return buffer: `v` itself for a call to `of`; and where `every` (an
/// optional answer), `__vb_<callee>` for the others, made and filled here when no value of the
/// callee asked for one (a cycle stops at the name, already made).  A callee [`chainable`]
/// refuses is left out.
fn chain_targets(
    data: &mut Data,
    v: u32,
    of: u32,
    calls: &[u32],
    every: bool,
) -> Vec<(u32, (u32, u16))> {
    let mut out = Vec::new();
    for &g in calls {
        let Some(at) = data.def(g).hidden_return_buffer_attr() else {
            continue;
        };
        let Ok(at) = u16::try_from(at) else {
            continue;
        };
        let target = if g == of {
            v
        } else if data.copied_answers.contains(&g) {
            g
        } else if every && chainable(data, g) {
            // The parser files a value body under the source that made the value, so the name
            // is looked up over every definition, not in one source's names.
            let name = format!("__vb_{}", data.def(g).name);
            let known = (0..data.definitions())
                .find(|&d| data.def(d).name == name)
                .unwrap_or(u32::MAX);
            if known == u32::MAX {
                let t = data.add_ir_twin(
                    g,
                    crate::twins::Assumption::Variant("value body"),
                    &name,
                    "a function value answers in its return buffer (@PLN239 P4 S7)",
                );
                fill_record_value_body(data, t, g);
                t
            } else {
                known
            }
        } else {
            continue;
        };
        out.push((g, (target, at)));
    }
    out
}

/// The functions `f`'s body calls that may answer a borrow: itself, or a callee answering an
/// argument — one that answers a copy of it in its buffer ([`Data::copied_answers`]) included,
/// since that buffer has to be `f`'s own.
fn borrowing_calls(data: &Data, f: u32) -> Vec<u32> {
    let mut calls = Vec::new();
    data.body(f).code.walk(&mut |n| {
        if let Value::Call(g, _) = n
            && !calls.contains(g)
            && !is_projection(data, *g)
            && data.loft_defined(*g)
            && (*g == f
                || crate::use_analysis::may_return_a_borrow(data, *g)
                || data.copied_answers.contains(&f) && data.copied_answers.contains(g))
        {
            calls.push(*g);
        }
    });
    calls
}

fn answers_param_whole_in(
    data: &Data,
    f: u32,
    i: usize,
    mask: u64,
    fn_ref: bool,
    open: &[(u32, u64)],
) -> Result<(), &'static str> {
    param_leaves_whole(data, f, i, mask, fn_ref, open, false)
}

/// [`answers_param_whole_in`]; `through_value`: for the owning version a function value's call
/// reaches (`by_value`).
fn param_leaves_whole(
    data: &Data,
    f: u32,
    i: usize,
    mask: u64,
    fn_ref: bool,
    open: &[(u32, u64)],
    through_value: bool,
) -> Result<(), &'static str> {
    let def = data.def(f);
    let def_body = data.body(f);
    let attrs = def.attributes();
    let p = def_body.variables.var(attrs[i].var_name());
    if def.returned().depend().iter().any(|&d| {
        d != u16::MAX
            && usize::from(d) != i
            // A lambda's record, the callee's own, is not one of them.
            && !(fn_ref && matches!(
                crate::data::DepEntry::decode(d),
                crate::data::DepEntry::CalleeFrame(_)
            ))
            && (d >= 64 || mask & (1u64 << d) == 0)
            && !attrs.get(usize::from(d)).is_some_and(|a| a.hidden)
    }) {
        return Err("the return may answer another parameter");
    }
    // A parameter is never the target of `=` (`@FR-F-ParamNoAssign`); a callee whose body still
    // writes the parameter's slot (`writes_slot_here`, a lowering of the compiler's) stays
    // shared.
    // A call through a fn-ref counts as a write of every slot (a closure may write what it
    // captured, `@FR-L-CapWrite`); a parameter no closure of the callee captured is not reached
    // that way.  Asked for a fn-ref parameter only, so a record's decision is unchanged.
    let uncaptured = fn_ref && !def_body.variables.is_captured(p);
    if def_body.code.any_node(&mut |n| {
        // Reading which function a parameter names writes nothing: a closure's build does.
        // A closure the callee was given was made before the callee ran: it captured none of its
        // parameters.
        // And one it made over a closure parameter cannot give that parameter another.
        let given = |v: u16| through_value && (fn_ref || def_body.variables.is_argument(v));
        let writes_nothing = matches!(n, Value::CallRef(v, _) if uncaptured || given(*v))
            || (fn_ref && matches!(n, Value::FnRefDnr(_)));
        !writes_nothing && crate::use_analysis::writes_slot_here(n, p, data, false)
    }) {
        return Err("the callee writes the parameter's slot");
    }
    if fn_ref
        && !captured_once(data, def_body, p)
        && !(through_value && exit_owner::told(data, def_body, p))
    {
        return Err("a closure of the callee holds the parameter, and not as its one owner");
    }
    // The moved body owns these: an exit may hand one on (`given_at_exits`).
    let hands_on =
        fn_ref && crate::env_once!(std::env::var_os("LOFT_NO_CALLED_ARGUMENT_ANSWER").is_none());
    let given: Vec<u16> = attrs
        .iter()
        .take(64)
        .enumerate()
        .filter(|(q, _)| hands_on && mask & (1u64 << q) != 0)
        .map(|(_, a)| def_body.variables.var(a.var_name()))
        .filter(|&v| !def_body.variables.is_captured(v))
        .collect();
    let mut ok = true;
    let mut answered = false;
    let is_p = |x: &Value| matches!(last_value(x), Value::Var(y) if *y == p);
    def_body.code.walk(&mut |n| {
        if let Value::Return(x) = n {
            ok = ok && leaf_answers(data, f, p, x, true, &given, open);
            answered = answered || is_p(x);
        }
    });
    let tail = match def_body.code.unspan() {
        Value::Block(bl) => {
            let valued = bl.result != Type::Void;
            !valued
                || bl.operators.last().is_none_or(|l| {
                    answered = answered || is_p(l);
                    leaf_answers(data, f, p, l, true, &given, open)
                })
        }
        _ => true,
    };
    if !(ok && tail) {
        return Err("an exit answers a view of the parameter, or the parameter in an arm");
    }
    // A callee that never answers a RECORD parameter gains nothing from the move: the shared
    // bind frees the store after the call, or reuses it in place as the call's buffer
    // (`nrvo_collapse_tail_set`), where the moved body would guard its own release.  A fn-ref's
    // shared bind asks at run time whether the answer is the closure it displaced, so the move
    // takes it whether or not an exit answers it: the callee knows which exit does.
    if answered || fn_ref {
        Ok(())
    } else {
        Err("no exit answers the parameter")
    }
}

/// Which local `n`, a statement of a closure's build, puts the closure of in the record, with
/// that record's local: `OpSetDbRef(record, at, OpFnRefClosure(local))`.
fn closure_captured(n: &Value, set_slot: u32, closure_of: u32) -> Option<(u16, u16)> {
    let Value::Call(op, args) = n.unspan() else {
        return None;
    };
    let [record, _, value] = args.as_slice() else {
        return None;
    };
    match (record.unspan(), value.unspan()) {
        (Value::Var(holder), Value::Call(read, of)) if *op == set_slot && *read == closure_of => {
            match of.first()?.unspan() {
                Value::Var(local) => Some((*holder, *local)),
                _ => None,
            }
        }
        _ => None,
    }
}

/// `@FR-L-CapOwn` — is the closure parameter `p` of `def` held by no closure `def` builds, or by
/// one, built once, whose record has an owner slot for it (`p__own`)?  That record can then own
/// it.  A closure that captures another name for it has no such slot.
fn captured_once(data: &Data, def_body: &crate::data::Body, p: u16) -> bool {
    fn walk(n: &Value, in_loop: bool, seen: &mut impl FnMut(&Value, bool)) {
        seen(n, in_loop);
        let in_loop = in_loop || matches!(n, Value::Loop(_));
        n.for_each_child(&mut |c| walk(c, in_loop, seen));
    }
    let (set_slot, closure_of) = (data.def_nr("OpSetDbRef"), data.def_nr("OpFnRefClosure"));
    let vars = &def_body.variables;
    let slot = format!("{}__own", vars.name(p));
    let names_p = |x: u16| {
        let (mut work, mut met) = (vec![x], Vec::new());
        while let Some(y) = work.pop() {
            if y == p {
                return true;
            }
            if y < vars.count() && !met.contains(&y) {
                met.push(y);
                work.extend(vars.tp(y).depend());
            }
        }
        false
    };
    let mut builds = 0;
    let mut ok = true;
    walk(&def_body.code, false, &mut |n, in_loop| {
        // A `Span` and the call in it are one statement.
        if matches!(n, Value::Span(..)) {
            return;
        }
        let Some((record, x)) = closure_captured(n, set_slot, closure_of) else {
            return;
        };
        if x == p {
            builds += 1;
            let has_slot = matches!(vars.tp(record).base(), Type::Reference(r, _)
                if data.attr(*r, &slot) != usize::MAX);
            ok = ok && has_slot && !in_loop;
        } else {
            ok = ok && !names_p(x);
        }
    });
    ok && builds <= 1
}

/// The record a build gives the closure of moved parameter `own` owns it: write its owner slot
/// beside the capture, `at` the slot's place in a record type.
fn adopt_captured(
    n: &mut Value,
    own: u16,
    vars: &Function,
    set_slot: u32,
    closure_of: u32,
    at: &mut impl FnMut(u32) -> Option<u16>,
) {
    if let Value::Block(bl) = n {
        let mut i = 0;
        while i < bl.operators.len() {
            if let Some((record, x)) = closure_captured(&bl.operators[i], set_slot, closure_of)
                && x == own
                && let Type::Reference(r, _) = vars.tp(record).base()
                && let Some(slot) = at(*r)
            {
                let closure = Value::Call(closure_of, vec![Value::Var(own)]);
                let take = vec![Value::Var(record), Value::Int(i32::from(slot)), closure];
                bl.operators.insert(i + 1, Value::Call(set_slot, take));
                i += 1;
            }
            i += 1;
        }
    }
    n.for_each_child_mut(&mut |c| adopt_captured(c, own, vars, set_slot, closure_of, at));
}

/// The value a block yields: its last operator, through nested blocks.
fn last_value(v: &Value) -> &Value {
    match v.unspan() {
        Value::Block(bl) => bl.operators.last().map_or(v, last_value),
        other => other,
    }
}

/// The locals of `given` that `call` reads exactly once.
fn read_once(call: &Value, given: &[u16]) -> Vec<u16> {
    let times = |v: u16| {
        let mut n = 0;
        call.walk(&mut |x| {
            n += usize::from(matches!(x, Value::Var(w) | Value::CallRef(w, _) | Value::FnRef(_, w, _) if *w == v));
        });
        n
    };
    given.iter().copied().filter(|&v| times(v) == 1).collect()
}

/// `whole`: `val` is an exit's value as it is, not an arm of a value `if`.  The scope pass
/// delivers a value `if` through a join temporary whose bind COPIES an owned local, so the
/// parameter answered in an arm would leave the moved store unowned: it is answered only as a
/// whole exit.
fn leaf_answers(
    data: &Data,
    f: u32,
    p: u16,
    val: &Value,
    whole: bool,
    given: &[u16],
    open: &[(u32, u64)],
) -> bool {
    let vars = &data.body(f).variables;
    let leaf = |l: &Value, whole: bool| leaf_answers(data, f, p, l, whole, given, open);
    match val.unspan() {
        Value::Var(x) if *x == p => whole,
        Value::Null | Value::Return(_) | Value::Break(_) | Value::Continue(_) => true,
        Value::If(_, t, e) => leaf(t, whole) && leaf(e, whole),
        Value::Block(bl) => bl.operators.last().is_none_or(|l| leaf(l, whole)),
        Value::Insert(ops) => ops.last().is_none_or(|l| leaf(l, whole)),
        // `@FR-L-CapOwn` — a lambda's record holds what it captured, the parameter included, and
        // leaves with it.
        Value::FnRef(..) if is_fn_ref(vars.tp(p)) => true,
        // A call handed the parameter answers the callee's view of it, or its own; one handed only
        // closures nothing names is moved in its turn.
        Value::Call(..)
            if is_fn_ref(vars.tp(p))
                && answers_fn(data, val.unspan())
                && (crate::scopes::released_here(val, vars, data)
                    || moved_closures(data, f, vars, val, &read_once(val, given), open)
                        .is_some()) =>
        {
            true
        }
        // A call through a value is handed the parameter in its turn (`by_value`).
        Value::CallRef(..)
            if is_fn_ref(vars.tp(p))
                && by_value::hands_on(data, f, val, &read_once(val, given)) =>
        {
            true
        }
        _ => match crate::use_analysis::ownership_of(data, f, val) {
            Own::Owned => true,
            Own::Borrowed { base } | Own::Join { base } => {
                base != u16::MAX && base != p && !vars.tp(base).depend().contains(&p)
            }
            Own::Unknown => false,
        },
    }
}

/// Build `f`'s variant with the parameters in `mask` moved in: a copy whose body binds each to
/// an owned local at entry (`_mv_N = OpRefAlias(param)`) and reads the local everywhere it read
/// the parameter, and whose return names none of the moved parameters — the answer is a
/// store the caller owns.
fn variant(data: &mut Data, database: &crate::database::Stores, f: u32, mask: u64) -> u32 {
    let name = format!("{}@mv{mask}", data.def(f).name);
    let v = data.add_ir_twin(
        f,
        crate::twins::Assumption::Moved(mask),
        &name,
        "a moved parameter (@PLN239 P4 S4)",
    );
    let alias = data.def_nr("OpRefAlias");
    let (set_slot, closure_of) = (data.def_nr("OpSetDbRef"), data.def_nr("OpFnRefClosure"));
    let mut def = data.definitions[v as usize].clone();
    let mut def_body = data.bodies[v as usize].clone();
    let returned = def.returned.clone();
    let kept: Vec<u16> = returned
        .depend()
        .into_iter()
        .filter(|&d| d == u16::MAX || d >= 64 || mask & (1u64 << d) == 0)
        .collect();
    let new_returned = returned.with_deps(&crate::data::Deps::attrs(kept));
    let mut code = std::mem::replace(&mut def_body.code, Value::Null);
    // The body's result type is the return type, its deps ATTRIBUTE indices that the frame
    // renumber below would read as variables: set it from the new return, not renumbered.
    let (scope, result_is_return) = match &code {
        Value::Block(bl) => (bl.scope, bl.result == returned),
        _ => (0, false),
    };
    let mut entry = Vec::new();
    for i in 0..64usize {
        if mask & (1u64 << i) == 0 || i >= def.attributes.len() {
            continue;
        }
        let p = def_body.variables.var(def.attributes[i].var_name());
        let tp = def_body.variables.tp(p).clone();
        let own = def_body.variables.add_unique("mv", &tp, scope);
        let at_exits = (is_fn_ref(&tp)
            && (!captured_once(data, data.body(f), p)
                || exit_owner::beside_itself(data, data.body(f), p)))
        .then(|| {
            // One exit per arm: each says which closure it leaves with.
            exit_by_arm(&mut code);
            exit_owner::plan(data, data.body(f), p)
        });
        // The local is read wherever the parameter was, so it carries the parameter's count:
        // a fresh local's single use reads as a last use, and the bytecode writer's last-use
        // move (`gen_set_first_ref_var_copy`) would take its store at a bind that copies.
        let mentions = def_body.variables.save_mentions(p);
        def_body.variables.restore_mentions(own, mentions);
        code.renumber_frame_var(p, own);
        def_body.variables.renumber_frame_in_types(p, own);
        // A record is bound as itself (`OpRefAlias`, no copy); a fn-ref is a plain value whose
        // closure the local now owns.
        let bind = if is_fn_ref(&tp) {
            let own_slot = |record: u32| {
                let slot = format!("{}__own", def_body.variables.name(p));
                let at = database.position(data.def(record).known_type(), &slot);
                (at != u16::MAX).then_some(at)
            };
            if let Some(exits) = &at_exits {
                exit_owner::take(&mut code, exits, (set_slot, closure_of), &|record| {
                    let Type::Reference(r, _) = def_body.variables.tp(record).base() else {
                        return None;
                    };
                    let closure = Value::Call(closure_of, vec![Value::Var(own)]);
                    let at = Value::Int(i32::from(own_slot(*r)?));
                    Some(Value::Call(set_slot, vec![Value::Var(record), at, closure]))
                });
            } else {
                adopt_captured(
                    &mut code,
                    own,
                    &def_body.variables,
                    set_slot,
                    closure_of,
                    &mut |r| own_slot(r),
                );
            }
            Value::Var(p)
        } else {
            Value::Call(alias, vec![Value::Var(p)])
        };
        entry.push(Value::Set(own, Box::new(bind)));
        if usize::from(def.returned_ref_param) == i {
            def.returned_ref_param = u16::MAX;
        }
    }
    if let Value::Block(bl) = &mut code {
        if result_is_return {
            bl.result = new_returned.clone();
        }
        bl.operators.splice(0..0, entry);
    }
    def_body.code = code;
    def.returned = new_returned;
    if is_fn_ref(&def.returned) {
        exit_by_arm(&mut def_body.code);
    }
    data.definitions[v as usize] = def;
    data.bodies[v as usize] = def_body;
    v
}

/// `@FR-L-CapOwn` — write each exit of `body` that is a value branch as one exit per arm
/// (`if c { made(9) } else { f }` as `if c { return made(9); } else { return f; }`).  Which arm
/// runs says whether the moved closure is answered or released, and a release stands before an
/// exit, not inside a value.
pub(crate) fn exit_by_arm(body: &mut Value) {
    fn branches(val: &Value) -> bool {
        match val.unspan() {
            Value::If(..) => true,
            Value::Block(bl) => bl.operators.last().is_some_and(branches),
            _ => false,
        }
    }
    fn leave(val: &mut Value) {
        match val.unspan_mut() {
            Value::If(_, t, e) => {
                leave(t);
                leave(e);
            }
            Value::Block(bl) if !bl.operators.is_empty() => {
                leave(bl.operators.last_mut().expect("not empty"));
                bl.result = Type::Never;
            }
            Value::Return(_) | Value::Break(_) | Value::Continue(_) => {}
            other => {
                let answer = std::mem::replace(other, Value::Null);
                *other = Value::Return(Box::new(answer));
            }
        }
    }
    fn returns(n: &mut Value) {
        if let Value::Return(x) = n
            && branches(x)
        {
            let mut answer = std::mem::replace(&mut **x, Value::Null);
            leave(&mut answer);
            *n = answer;
        }
        n.for_each_child_mut(&mut returns);
    }
    returns(body);
    if let Value::Block(bl) = body.unspan_mut()
        && let Some(last) = bl.operators.last_mut()
        && branches(last)
    {
        leave(last);
    }
}

/// Is `v` the name of a closure the author wrote inside a call (`scopes::name_built_arguments`),
/// whose record can leave this frame with it?
fn built_argument(data: &Data, function: &Function, code: &Value, v: u16) -> bool {
    function.is_compiler_generated(v) && crate::scopes::leaves_with(data, function, code, v)
}

/// Can a name other than `v` hold the closure `v` holds?  Another fn-ref local whose deps name
/// `v` (`g = f`), or a closure record the frame builds (its fn-ref locals are then P5's to
/// release by store identity).
fn fnref_shared(function: &Function, v: u16) -> bool {
    (0..function.count()).any(|u| {
        u != v
            && (function.label(u).starts_with("___clos_")
                || (is_fn_ref(function.tp(u)) && function.tp(u).depend().contains(&v)))
    })
}
