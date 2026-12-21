// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-R-HostStore` (@PLN219) — a recursion that writes its result back into the field it came
//! from builds that result in the field's own store.
//!
//! `t.left = insert_rec(t.left, k)` hands the callee a return buffer; a callee that answers a
//! fresh record builds it there, in a store of its own, and the write-back (`write_back_call`)
//! copied it into `t`'s store and freed the buffer's store — a store made and freed per call.
//! Where every answer of the callee is its own argument (the field's child, handed in) or its
//! return buffer, the caller hands it a buffer naming `t`'s STORE (`OpStoreBuf`): the callee's
//! `OpDatabase` claims the record there, and the field ADOPTS it by its number
//! (`OpAdoptChildRec`); the argument handed back is the child the field already holds.
//!
//! The LITERAL clause is the callee half of the same move: `Add { l: gen(…), r: gen(…) }` builds
//! the node, then calls `gen` for each child with a buffer of its own and copies the answer into
//! the node's field (`OpSetChildRec`), freeing the answer's store.  Where every answer of the
//! callee is its return buffer, the call is handed a buffer naming the NODE's store, the field
//! adopts the record by number, and the answer's store is freed only where it is not the
//! node's (a fallback copy).  A callee whose literal exits build into its buffer
//! (`@FR-R-Place`'s callee clause) is such a callee; the recursion then builds the whole tree
//! in the store its first caller names.
//!
//! Decided after every body is settled, on the callee's final IR.  `LOFT_NO_HOST_STORE=1`.

use crate::data::{Data, DefType, Value};

/// Rewrite every admitted write-back in `fresh`, the functions the scope pass is checking.
pub fn rewrite_program(data: &mut Data, fresh: &[u32]) {
    if std::env::var("LOFT_NO_HOST_STORE").is_ok_and(|v| v != "0") {
        return;
    }
    let ids = Ids {
        free_ref: data.def_nr("OpFreeRef"),
        free_distinct: data.def_nr("OpFreeRefIfDistinct"),
        set_child: data.def_nr("OpSetChildRec"),
        adopt: data.def_nr("OpAdoptChildRec"),
        store_buf: data.def_nr("OpStoreBuf"),
        get_field: data.def_nr("OpGetField"),
        from_child: data.def_nr("OpRefFromChildRec"),
        is_null: data.def_nr("OpRefIsNull"),
    };
    if [ids.adopt, ids.store_buf].contains(&u32::MAX) {
        return;
    }
    for &d_nr in fresh {
        if data.def_type(d_nr) != DefType::Function
            || !calls(&data.definitions[d_nr as usize].code, ids.set_child)
        {
            continue;
        }
        // The proof reads the callee's code, and a recursion's callee is this function: it is
        // read from a snapshot taken before the rewrite takes the body out.
        let snapshot = data.definitions[d_nr as usize].code.clone();
        let mut code = std::mem::replace(&mut data.definitions[d_nr as usize].code, Value::Null);
        let mut n = 0;
        let me = Me {
            d_nr,
            code: &snapshot,
        };
        rewrite(&mut code, data, &ids, &me, &mut n);
        data.definitions[d_nr as usize].code = code;
        if n > 0 {
            let _census = crate::rewrite_census::InBody::enter("ir", data.def(d_nr).name());
            // @decline-owed: the literal-field clause (`literal_clause`) reports none of its
            //   refusals; the write-back and the result gate do
            crate::rewrite_census::fired("R-HostStore", n);
        }
    }
    crate::host_result::rewrite_program(data);
}

/// Whether `n` calls `op` anywhere.  Both clauses rewrite only at an `OpSetChildRec` (the
/// write-back's adopt and the literal field's write), so a body without one is skipped before
/// the snapshot below, which would otherwise copy every function's IR on every compile.
fn calls(n: &Value, op: u32) -> bool {
    if matches!(n.unspan(), Value::Call(f, _) if *f == op) {
        return true;
    }
    let mut found = false;
    n.for_each_child(&mut |c| found = found || calls(c, op));
    found
}

/// The function being rewritten, with its body as it was before the rewrite.
struct Me<'a> {
    d_nr: u32,
    code: &'a Value,
}

fn code_of<'a>(data: &'a Data, me: &'a Me, f: u32) -> &'a Value {
    if f == me.d_nr {
        me.code
    } else {
        data.def(f).code()
    }
}

struct Ids {
    free_ref: u32,
    free_distinct: u32,
    set_child: u32,
    adopt: u32,
    store_buf: u32,
    get_field: u32,
    from_child: u32,
    is_null: u32,
}

fn same(a: &Value, b: &Value) -> bool {
    match (a.unspan(), b.unspan()) {
        (Value::Var(x), Value::Var(y)) => x == y,
        (Value::Int(x), Value::Int(y)) => x == y,
        (Value::Call(f, xs), Value::Call(g, ys)) => {
            f == g && xs.len() == ys.len() && xs.iter().zip(ys).all(|(x, y)| same(x, y))
        }
        _ => false,
    }
}

fn rewrite(n: &mut Value, data: &Data, ids: &Ids, me: &Me, count: &mut usize) {
    if let Value::Block(bl) = n.unspan()
        && bl.name == "write_back_call"
        && std::env::var("LOFT_TRACE_HOST_STORE").is_ok()
    {
        eprintln!(
            "[host-store] write-back {:?}",
            admit_why(&bl.operators, data, ids, me)
        );
    }
    if let Value::Block(bl) = n.unspan()
        && bl.name == "write_back_call"
        && crate::rewrite_census::declines_wanted()
        && admit(&bl.operators, data, ids, me).is_none()
    {
        crate::rewrite_census::declined_in(
            "R-HostStore",
            data.def(me.d_nr).name(),
            &bl.scope.to_string(),
            admit_why(&bl.operators, data, ids, me),
        );
    }
    if let Value::Block(bl) = n.unspan_mut()
        && bl.name == "write_back_call"
        && bl.operators.len() >= 2
        && let Some(plan) = admit(&bl.operators, data, ids, me)
    {
        let Plan {
            host,
            buf_at,
            callee,
            arg_at,
        } = plan;
        let answer_in_host = answer_in_host(data, ids, me, host, callee, arg_at);
        if let Value::Set(_, call) = bl.operators[0].unspan_mut()
            && let Value::Call(_, args) = call.unspan_mut()
        {
            args[buf_at] = Value::Call(ids.store_buf, vec![Value::Var(host)]);
        }
        if let Value::Call(op, _) = bl.operators[1].unspan_mut() {
            *op = ids.adopt;
        }
        // The release of an answer in a store of its own goes where no answer can be one.  The
        // `if` is known by its branch: `write_back_call` guards that `OpFreeRefIfDistinct` and
        // nothing else.
        if answer_in_host
            && bl.operators.len() == 3
            && matches!(bl.operators[2].unspan(), Value::If(_, then, _)
                if matches!(then.unspan(), Value::Call(d, _) if *d == ids.free_distinct))
        {
            bl.operators.pop();
            crate::rewrite_census::fired("R-HostStore/static", 1);
        }
        *count += 1;
    }
    if let Value::Block(bl) = n.unspan_mut() {
        literal_clause(&mut bl.operators, data, ids, me, count);
    }
    n.for_each_child_mut(&mut |c| rewrite(c, data, ids, me, count));
}

/// The LITERAL clause: in one block, `lift = f(…, buf)` followed by
/// `OpSetChildRec(OpGetField(node, …), lift, tp)`, where `lift` is named nowhere else but by
/// its frees — the field of a record literal handed a call's answer.  Where every answer of
/// `f` is its buffer, `f` is handed `OpStoreBuf(node)`, the field adopts the answer by number,
/// and each `OpFreeRef(lift)` becomes `OpFreeRefIfDistinct(lift, node)`: the answer's store
/// is freed only where it is not the node's.
fn literal_clause(ops: &mut Vec<Value>, data: &Data, ids: &Ids, me: &Me, count: &mut usize) {
    let trace = std::env::var("LOFT_TRACE_HOST_STORE").is_ok();
    // An index walk, not a range: an admitted site inserts its free into `ops`.
    let mut next = 0;
    while next + 1 < ops.len() {
        let i = next;
        next += 1;
        let Some((lift, host, buf_at)) = literal_site(&ops[i], &ops[i + 1], data, ids, me) else {
            continue;
        };
        let vars = data.def(me.d_nr).variables();
        let here: usize = ops.iter().map(|o| uses(o, lift)).sum();
        if !vars.is_compiler_generated(lift)
            || here != uses(me.code, lift)
            || !lift_only_freed(ops, lift, i, ids)
        {
            if trace {
                eprintln!("[host-store] literal field: its answer is named elsewhere");
            }
            continue;
        }
        if let Value::Set(_, call) = ops[i].unspan_mut()
            && let Value::Call(_, args) = call.unspan_mut()
        {
            args[buf_at] = Value::Call(ids.store_buf, vec![Value::Var(host)]);
        }
        // The answer's store is released once, where it is not the node's: by the lift's
        // own frees made distinct from the node below, or — where the scope pass already
        // gave the store to the write (`OpSets::freed_source_arg`) and the lift keeps no
        // free — by one distinct free right after the adopt, before the lift is read back
        // as null.
        let lift_freed = ops.iter().any(|op| {
            matches!(op.unspan(), Value::Call(f, args)
                if *f == ids.free_ref
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == lift))
        });
        if let Value::Call(op, args) = ops[i + 1].unspan_mut() {
            *op = ids.adopt;
            if let Some(Value::Int(tp)) = args.get_mut(2) {
                *tp &= i32::from(crate::keys::COPY_TP_MASK);
            }
        }
        if !lift_freed {
            ops.insert(
                i + 2,
                Value::Call(ids.free_distinct, vec![Value::Var(lift), Value::Var(host)]),
            );
        }
        for op in ops.iter_mut() {
            if let Value::Call(f, args) = op.unspan_mut()
                && *f == ids.free_ref
                && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == lift)
            {
                *f = ids.free_distinct;
                args.push(Value::Var(host));
            }
        }
        if trace {
            eprintln!("[host-store] literal field: admitted");
        }
        *count += 1;
    }
}

/// `lift = f(…)` then `OpSetChildRec(OpGetField(host, …), lift, …)` with `f` answering only its
/// buffer: the lift, the host and the buffer's argument position.
fn literal_site(
    bind: &Value,
    write: &Value,
    data: &Data,
    ids: &Ids,
    me: &Me,
) -> Option<(u16, u16, usize)> {
    let Value::Set(lift, call) = bind.unspan() else {
        return None;
    };
    let Value::Call(f, _) = call.unspan() else {
        return None;
    };
    let Value::Call(sc, sargs) = write.unspan() else {
        return None;
    };
    if *sc != ids.set_child
        || !matches!(sargs.get(1).map(Value::unspan), Some(Value::Var(x)) if x == lift)
    {
        return None;
    }
    let Value::Call(gf, ga) = sargs.first()?.unspan() else {
        return None;
    };
    let Some(Value::Var(host)) = ga.first().map(Value::unspan) else {
        return None;
    };
    if *gf != ids.get_field || data.def_type(*f) != DefType::Function {
        return None;
    }
    let buf_at = data.def(*f).hidden_return_buffer_attr()?;
    let buf = u16::try_from(buf_at).ok()?;
    let ok = callee_answers_only(data, me, *f, u16::MAX, buf);
    if std::env::var("LOFT_TRACE_HOST_STORE").is_ok() && !ok {
        eprintln!(
            "[host-store] literal field: {} answers something else, or uses its buffer otherwise",
            data.def(*f).name()
        );
    }
    ok.then_some((*lift, *host, buf_at))
}

/// Is `lift` named, outside its bind at `at` and the field write after it, only by a null
/// init or an `OpFreeRef` in this block?
fn lift_only_freed(ops: &[Value], lift: u16, at: usize, ids: &Ids) -> bool {
    ops.iter().enumerate().all(|(j, op)| {
        if j == at || j == at + 1 {
            return true;
        }
        match op.unspan() {
            Value::Set(x, v) if *x == lift => matches!(v.unspan(), Value::Null),
            Value::Call(f, args)
                if *f == ids.free_ref
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(x)) if *x == lift) =>
            {
                true
            }
            other => !other.names_var_here(lift) && !mentions(other, lift),
        }
    })
}

/// The non-null mentions of `x`: its reads and its non-null sets.
fn uses(code: &Value, var: u16) -> usize {
    let mut count = 0;
    code.walk(&mut |node| match node {
        Value::Var(seen) if *seen == var => count += 1,
        Value::Set(seen, rhs) if *seen == var && !matches!(rhs.unspan(), Value::Null) => {
            count += 1;
        }
        _ => {}
    });
    count
}

fn mentions(v: &Value, x: u16) -> bool {
    let mut hit = false;
    v.walk(&mut |n| {
        if matches!(n, Value::Var(y) | Value::Set(y, _) if *y == x) {
            hit = true;
        }
    });
    hit
}

/// Why `admit` refuses, for `LOFT_TRACE_HOST_STORE`.
fn admit_why(ops: &[Value], data: &Data, ids: &Ids, me: &Me) -> &'static str {
    if ops.len() < 2 {
        return "short block";
    }
    let Value::Set(_, call) = ops[0].unspan() else {
        return "first op is not the call's bind";
    };
    let Value::Call(f, args) = call.unspan() else {
        return "the bind is not a call";
    };
    let Value::Call(sc, sargs) = ops[1].unspan() else {
        return "second op is not a call";
    };
    if *sc != ids.set_child {
        return "second op is not OpSetChildRec";
    }
    let Some(field) = sargs.first() else {
        return "no field";
    };
    let def = data.def(*f);
    let Some(buf_at) = def.hidden_return_buffer_attr() else {
        return "no hidden buffer";
    };
    let child = Value::Call(ids.from_child, vec![field.clone()]);
    let Some(arg_at) = args.iter().position(|a| same(a, &child)) else {
        return "no argument is the field's child";
    };
    if !callee_answers_only(data, me, *f, arg_at as u16, buf_at as u16) {
        return "the callee answers something else, or uses its buffer otherwise";
    }
    if admit(ops, data, ids, me).is_some() {
        "admitted"
    } else {
        "host not a variable"
    }
}

/// An admitted write-back: the host variable, the buffer's argument position, the callee and
/// the position of the argument that is the field's child.
struct Plan {
    host: u16,
    buf_at: usize,
    callee: u32,
    arg_at: usize,
}

/// Is every answer of an admitted write-back in the host's own store, so that the parser's
/// `if OpDistinctStore(r, host) OpFreeRefIfDistinct(r, …)` after the adopt can never free?
/// The callee answers its argument, its buffer or null (`answers_only`).  The argument is the
/// field's child, a record in the host's store, unless the callee rebinds it; the buffer is
/// `OpStoreBuf(host)`, a store buffer naming the host's store, unless the host is null at the
/// call — a write to a field of null does nothing, and the callee then mints a store of its
/// own, which the test releases.  So: the host is not null at the call, by its type or by a
/// leading `if host == null { return … }` after which nothing rebinds it, and the callee never
/// writes the slot of the parameter the child arrives in.  `LOFT_NO_HOST_STORE_STATIC=1` keeps
/// the test.
fn answer_in_host(data: &Data, ids: &Ids, me: &Me, host: u16, callee: u32, arg_at: usize) -> bool {
    if std::env::var("LOFT_NO_HOST_STORE_STATIC").is_ok_and(|v| v != "0") {
        return false;
    }
    let Ok(arg) = u16::try_from(arg_at) else {
        return false;
    };
    let vars = data.def(me.d_nr).variables();
    let tp = vars.tp(host);
    if !matches!(tp.base(), crate::data::Type::Reference(_, _)) {
        return false;
    }
    let non_null = !tp.peel_optional().1 || guarded_after(me.code, ids, host, data);
    let trace = std::env::var("LOFT_TRACE_HOST_STORE").is_ok();
    if !non_null {
        if trace {
            eprintln!("[host-store]   the release stays: the host may be null at the call");
        }
        return false;
    }
    if callee_rebinds(data, me, callee, arg) {
        if trace {
            eprintln!("[host-store]   the release stays: the callee rebinds its argument");
        }
        return false;
    }
    true
}

/// Does `code` open — past null inits, binds of `host` and line markers — with `if
/// OpRefIsNull(host) {…}` whose branch never falls through (a `never` block: it returns), with
/// no statement after it writing `host`'s slot?  Then every later statement runs with `host`
/// not null: a parameter tested on entry, or a moved variant's owned local (`_mv_N =
/// OpRefAlias(p)`, `variants`) tested where the parameter was.
fn guarded_after(code: &Value, ids: &Ids, host: u16, data: &Data) -> bool {
    let Value::Block(bl) = code.unspan() else {
        return false;
    };
    for (i, stmt) in bl.operators.iter().enumerate() {
        match stmt.unspan() {
            Value::Line(_) | Value::Null => {}
            Value::Set(x, v) if *x == host || matches!(v.unspan(), Value::Null) => {}
            Value::If(test, then, _) => {
                return matches!(test.unspan(), Value::Call(d, a)
                    if *d == ids.is_null
                        && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == host))
                    && matches!(then.unspan(), Value::Block(b) if matches!(b.result.base(), crate::data::Type::Never))
                    && !bl.operators[i + 1..].iter().any(|op| {
                        op.any_node(&mut |n| {
                            crate::use_analysis::writes_slot_here(n, host, data, false)
                        })
                    });
            }
            _ => return false,
        }
    }
    false
}

/// The plan of an admitted write-back.
fn admit(ops: &[Value], data: &Data, ids: &Ids, me: &Me) -> Option<Plan> {
    let Value::Set(r, call) = ops[0].unspan() else {
        return None;
    };
    let Value::Call(f, args) = call.unspan() else {
        return None;
    };
    let Value::Call(sc, sargs) = ops[1].unspan() else {
        return None;
    };
    if *sc != ids.set_child
        || !matches!(sargs.get(1).map(Value::unspan), Some(Value::Var(x)) if x == r)
    {
        return None;
    }
    let field = sargs.first()?;
    let Value::Call(gf, ga) = field.unspan() else {
        return None;
    };
    let Some(Value::Var(host)) = ga.first().map(Value::unspan) else {
        return None;
    };
    if *gf != ids.get_field {
        return None;
    }
    let def = data.def(*f);
    let buf_at = def.hidden_return_buffer_attr()?;
    let child = Value::Call(ids.from_child, vec![field.clone()]);
    let arg_at = args.iter().position(|a| same(a, &child))?;
    let (Ok(buf), Ok(arg)) = (u16::try_from(buf_at), u16::try_from(arg_at)) else {
        return None;
    };
    callee_answers_only(data, me, *f, arg, buf).then_some(Plan {
        host: *host,
        buf_at,
        callee: *f,
        arg_at,
    })
}

/// The answer a header carries for `d` (`FACT_HOST_ANSWERS`, @PLN249 B10): `b` where every
/// answer is its hidden buffer, each parameter `p` where every answer is `p` or the buffer, and
/// `r<p>` beside such a `p` the body rebinds.  Absent where `d` has no hidden buffer or none
/// holds: the clauses then decline, as they do for a body that answers otherwise.
pub(crate) fn host_answers_fact(data: &Data, d: u32) -> Option<String> {
    let buf = u16::try_from(data.def(d).hidden_return_buffer_attr()?).ok()?;
    let code = data.def(d).code();
    let mut out = Vec::new();
    if answers_only(code, u16::MAX, buf, data) {
        out.push("b".to_string());
    }
    let attrs = data.def(d).attributes();
    for p in 0..u16::try_from(attrs.len()).unwrap_or(0) {
        if p == buf || attrs[p as usize].hidden || !answers_only(code, p, buf, data) {
            continue;
        }
        out.push(p.to_string());
        if code.any_node(&mut |n| crate::use_analysis::writes_slot_here(n, p, data, false)) {
            out.push(format!("r{p}"));
        }
    }
    (!out.is_empty()).then(|| out.join(" "))
}

/// [`answers_only`] of callee `f`: of its body here, or, for a callee placed from its header,
/// as that header says ([`host_answers_fact`]).
fn callee_answers_only(data: &Data, me: &Me, f: u32, arg: u16, buf: u16) -> bool {
    match crate::scopes::placed_fact(data, f, crate::scopes::FACT_HOST_ANSWERS) {
        Some(answer) => {
            let want = if arg == u16::MAX {
                "b".to_string()
            } else {
                arg.to_string()
            };
            data.def(f).hidden_return_buffer_attr() == Some(usize::from(buf))
                && answer.is_some_and(|a| a.split(' ').any(|t| t == want))
        }
        None => answers_only(code_of(data, me, f), arg, buf, data),
    }
}

/// Does callee `f` write the slot of its parameter `arg`?  A placed callee answers as its
/// header says, and one whose header holds no answer for `arg` is read as rebinding it.
fn callee_rebinds(data: &Data, me: &Me, f: u32, arg: u16) -> bool {
    match crate::scopes::placed_fact(data, f, crate::scopes::FACT_HOST_ANSWERS) {
        Some(answer) => {
            let (p, r) = (arg.to_string(), format!("r{arg}"));
            answer.is_none_or(|a| !a.split(' ').any(|t| t == p) || a.split(' ').any(|t| t == r))
        }
        None => code_of(data, me, f)
            .any_node(&mut |n| crate::use_analysis::writes_slot_here(n, arg, data, false)),
    }
}

/// Does every answer of the callee name its argument `arg` or its buffer `buf`, and does the
/// body use `buf` only as a buffer is used — minted by `OpDatabase`, its fields written, tested,
/// a witness of a release, answered?
fn answers_only(code: &Value, arg: u16, buf: u16, data: &Data) -> bool {
    fn tail(v: &Value) -> &Value {
        match v.unspan() {
            Value::Block(bl) => bl.operators.last().map_or(v, tail),
            other => other,
        }
    }
    let mut ok = true;
    let mut answers = 0;
    code.walk(&mut |n| {
        if !ok {
            return;
        }
        match n {
            Value::Return(e) => {
                answers += 1;
                if !matches!(tail(e), Value::Var(x) if *x == arg || *x == buf) {
                    if std::env::var("LOFT_TRACE_HOST_STORE").is_ok() {
                        eprintln!(
                            "[host-store]   answers {:?} (arg {arg}, buf {buf})",
                            tail(e)
                        );
                    }
                    ok = false;
                }
            }
            Value::Call(op, a) => {
                let name = data.def(*op).name();
                for (i, x) in a.iter().enumerate() {
                    if !matches!(x.unspan(), Value::Var(y) if *y == buf) {
                        continue;
                    }
                    let fine = match name {
                        "OpDatabase" | "OpGetField" | "OpRefIsNull" | "OpConvBoolFromRef"
                        | "OpStoreBuf" => i == 0,
                        "OpFreeRefIfDistinct" => i == 1,
                        n => n.starts_with("OpSet") && i == 0,
                    };
                    if !fine {
                        if std::env::var("LOFT_TRACE_HOST_STORE").is_ok() {
                            eprintln!("[host-store]   uses its buffer in {name} at {i}");
                        }
                        ok = false;
                    }
                }
            }
            Value::Set(x, _) if *x == buf => {
                if std::env::var("LOFT_TRACE_HOST_STORE").is_ok() {
                    eprintln!("[host-store]   sets its buffer");
                }
                ok = false;
            }
            _ => {}
        }
    });
    ok && answers > 0
}
