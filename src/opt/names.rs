// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I64 — Bytecode compiler (IR to bytecode): the analyses every backend asks

//! The program's functions as a compiled target names them: which are reachable from the
//! entry points, and the one identifier each is emitted under.  The identifier is a contract
//! between the code that writes a compiled library and the loader that finds its symbols, so
//! both ask here.

use crate::data::{Data, DefType, Type, Value};
use crate::data_store::ValueType;
use crate::fnref;
use crate::ir_node::IrNode;
use std::collections::{HashMap, HashSet, VecDeque};

/// Mark every function `node` can reach.  Recursion is delegated to
/// [`IrNode::for_each_child`] so the walk is TOTAL by construction: only the
/// node kinds needing extra *extraction* (a worker fn-nr riding as an integer
/// literal) appear below, never the tree shape itself.  A per-kind whitelist
/// here silently pruned the callee of a `Tuple` element, which was then never emitted.
pub(crate) fn collect_calls(node: IrNode, data: &Data, calls: &mut HashSet<u32>) {
    if node.kind() == ValueType::Call {
        let d = node.call_to();
        let args = node.call_args();
        calls.insert(d);
        // The parallel family passes its worker function as an integer literal that the
        // emitter resolves into a call of the worker by name.  Detect it here so the worker
        // is included in the reachable set — without this, the call names a function that
        // never gets emitted.  WHICH argument is
        // the one table `fnref::parallel_worker_arg`, shared with the value-record gate.
        if let Some((i, min)) = fnref::parallel_worker_arg(data.def(d).name())
            && args.len() >= min
            && args.get(i).kind() == ValueType::Int
            && args.get(i).int_value() >= 0
        {
            calls.insert(args.get(i).int_value() as u32);
        }
    }
    node.for_each_child(&mut |c| collect_calls(c, data, calls));
}

/// Recursively collect all `Int` literals from a value tree that may represent
/// fn-ref constants (e.g. inside `if`/`block` branches of a function-typed `Set`).
///
/// Callers pass a tree already known to PRODUCE a fn-ref, so every value
/// position in it is a candidate — recursion is delegated to
/// [`IrNode::for_each_child`] to keep the walk total (a fn-ref literal reaches
/// the same places any other value does: a `Tuple` element, a `break` value, a
/// nested `Set`).  `Call` is the one deliberate exception: there the fn-ref is
/// the call's RESULT, and its ARGUMENTS are ordinary integers that must not be
/// mistaken for def numbers.
/// Mark the functions a tuple literal reaches through its `fn(…)` members, at any depth
/// (loft#1069).
///
/// Read per member where arities match so only members the destination declares `fn(…)`
/// contribute; a tuple whose arity does not match falls back to scanning the whole value.
/// Reachability over-approximation is correctness-safe — it can only emit an unused candidate.
pub(crate) fn collect_tuple_fn_refs(elems: &[Type], inner: &Value, calls: &mut HashSet<u32>) {
    let Value::Tuple(items) = inner.unspan() else {
        collect_int_fn_refs(IrNode::Native(inner), calls);
        return;
    };
    if items.len() != elems.len() {
        collect_int_fn_refs(IrNode::Native(inner), calls);
        return;
    }
    for (e, item) in elems.iter().zip(items.iter()) {
        match e.base() {
            Type::Function(..) => collect_int_fn_refs(IrNode::Native(item), calls),
            Type::Tuple(nested) if nested.iter().any(crate::data::tuple_carries_fn_ref) => {
                collect_tuple_fn_refs(nested, item, calls);
            }
            _ => {}
        }
    }
}

pub(crate) fn collect_int_fn_refs(node: IrNode, calls: &mut HashSet<u32>) {
    match node.kind() {
        ValueType::Int => {
            let n = node.int_value();
            if n >= 0 {
                calls.insert(n as u32);
            }
        }
        // FnRef(d_nr, clos_var, _) is used for closure fn-refs.
        ValueType::FnRef => {
            let d = node.fnref_dnr();
            if d >= 0 {
                calls.insert(d.cast_unsigned());
            }
        }
        // See the doc comment: a call's args are values, not def numbers.
        ValueType::Call | ValueType::CallRef => {}
        _ => node.for_each_child(&mut |c| collect_int_fn_refs(c, calls)),
    }
}

/// Can definition `d` be the target of a function value?  It needs something to run: a body,
/// a native, or a `#c` binding.  An interface's method stub (`__iface_…`) has none, and a
/// plain integer equal to its number — `[30, 10, 20]` written into a `vector<i32>`, which the
/// `OpSetInt4` / `OpPushInt4` recovery below cannot tell from a lambda's number — must not
/// make it reachable: a backend that writes every reachable function refuses one it cannot
/// write, so the over-approximation stops being free (the C backend refused every such
/// vector).
fn can_be_fn_value(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    let def_body = data.body(d);
    def_body.code() != &Value::Null || !def.native().is_empty() || !def.c_sig.is_empty()
}

/// Is the integer `d`, met where a fn-ref MAY ride as a plain number (a field or element
/// write, a `yield`), a function value: a definition this program has, a function, no
/// operator, and [`can_be_fn_value`]?  The recoveries over-approximate, and this keeps the
/// over-approximation to definitions a backend can write.
fn fn_value_number(data: &Data, d: u32) -> bool {
    d < data.definitions()
        && matches!(data.def(d).def_type(), DefType::Function)
        && !data.def(d).name().starts_with("Op")
        && can_be_fn_value(data, d)
}

/// Scan a definition's code for fn-ref literals:
/// - `Set(var, Int(n))` where `var` has a `Function` or `Routine` type
/// - `Call(d, args)` where a parameter of `d` is `Function`/`Routine` typed and the
///   corresponding arg is `Int(n)`
///
/// These are function-pointer uses like `f = fn double_it` or `apply_fn(fn double_it, x)`.
pub(crate) fn collect_fn_ref_literals(
    val: &Value,
    data: &Data,
    variables: &crate::variables::Function,
    calls: &mut HashSet<u32>,
    // #263: true when the enclosing definition's return type is a fn-ref
    // (`Function`/`Routine`), so a fn-ref returned as a bare `d_nr`
    // (`return dbl` → `Value::Return(Value::Int(d_nr))`) stays reachable for
    // native `CallRef` dispatch.
    returns_fn: bool,
) {
    match val {
        Value::Set(var, inner) => {
            // Peel links as well as bare types (`@FR-B-Ref-Intro` gives `&τ` for every τ,
            // and `@FR-B-Ref-Uniform` puts linkage in the type via `peel_link`), so a
            // `d_nr` written through a `&fn(…)` parameter keeps that function reachable
            // for native dispatch.
            let slot_tp = variables.tp(*var).peel_link();
            if matches!(slot_tp, Type::Function(..) | Type::Routine(_)) {
                collect_int_fn_refs(IrNode::Native(inner), calls);
            }
            // loft#1069 — a fn-ref stored into a tuple member (`t: (fn(…), integer) =
            // (dbl, 1)`) rides as a plain `Int` inside `Value::Tuple` while `var`'s type
            // is `Tuple`.  Scan `fn(…)` members per element when arities match, falling
            // back to scanning the whole value (over-approximation only keeps unused
            // candidates reachable).
            if let Type::Tuple(elems) = variables.tp(*var)
                && elems.iter().any(crate::data::tuple_carries_fn_ref)
            {
                collect_tuple_fn_refs(elems, inner, calls);
            }
            collect_fn_ref_literals(inner, data, variables, calls, returns_fn);
        }
        // Tuple element assignment (`t.0 = inc`) writes the `d_nr` into a single member
        // without building a `Value::Tuple`, so check the target element's type directly.
        Value::TuplePut(var, idx, inner) => {
            if let Type::Tuple(elems) = variables.tp(*var)
                && elems
                    .get(*idx as usize)
                    .is_some_and(|e| matches!(e.base(), Type::Function(..)))
            {
                collect_int_fn_refs(IrNode::Native(inner), calls);
            }
            collect_fn_ref_literals(inner, data, variables, calls, returns_fn);
        }
        Value::Call(d, args) => {
            let callee = data.def(*d);
            // A fn-ref stored into a struct field lowers to
            // `OpSetInt4(target, pos, Int(<lambda d_nr>))` (see `parser/mod.rs::set_field_check`),
            // and a `vector<fn(…)>` literal's fused append lowers to
            // `OpPushInt4(vector, Int(<lambda d_nr>))`.  When the integer operand names a
            // valid function value (`fn_value_number`), mark it reachable for native
            // `CallRef` dispatch; over-approximation on plain int fields/elements is
            // correctness-safe.
            let fn_ref_operand = match callee.name.as_str() {
                "OpSetInt4" => args.get(2),
                "OpPushInt4" => args.get(1),
                _ => None,
            };
            if let Some(arg2) = fn_ref_operand
                && let Value::Int(dn) = arg2.unspan()
                && *dn >= 0
                && fn_value_number(data, *dn as u32)
            {
                calls.insert(*dn as u32);
            }
            for (idx, a) in args.iter().enumerate() {
                if idx < callee.attributes.len()
                    && matches!(
                        callee.attributes[idx].typedef,
                        Type::Function(..) | Type::Routine(_)
                    )
                {
                    collect_int_fn_refs(IrNode::Native(a), calls);
                }
            }
        }
        // Call through a fn-ref (`Value::CallRef(v_nr, args)`): read parameter types from
        // the fn-ref variable's own `Type::Function` so fn-ref arguments passed to a
        // lambda callee stay reachable for native dispatch (loft#1285).
        Value::CallRef(v_nr, args) => {
            if let Type::Function(param_types, ..) = variables.tp(*v_nr) {
                for (idx, a) in args.iter().enumerate() {
                    if idx < param_types.len()
                        && matches!(
                            param_types[idx].base(),
                            Type::Function(..) | Type::Routine(_)
                        )
                    {
                        collect_int_fn_refs(IrNode::Native(a), calls);
                    }
                }
            }
        }
        Value::Return(v) => {
            // #263: a fn-ref-returning fn whose return value is a bare d_nr
            // (`return dbl` → `Int(d_nr)`) — pick the Int up as a reachable
            // fn-ref literal.  `collect_int_fn_refs` recurses through any
            // block/if wrapping the return value too.
            if returns_fn {
                collect_int_fn_refs(IrNode::Native(v), calls);
            }
        }
        // FnRef inside a Block result (closure allocation block).
        Value::FnRef(d_nr, _, _) if *d_nr >= 0 => {
            calls.insert((*d_nr).cast_unsigned());
        }
        // `yield <fn-ref>` for a non-capturing closure lowers to `Value::Yield(Value::Int(d_nr))`.
        // Mark inner integers that satisfy `fn_value_number` reachable for native `CallRef`
        // dispatch (filtering out non-callable definitions such as bodyless interface stubs
        // when a generator yields plain integers).
        Value::Yield(inner) => {
            let mut yielded = HashSet::new();
            collect_int_fn_refs(IrNode::Native(inner), &mut yielded);
            calls.extend(yielded.into_iter().filter(|&d| fn_value_number(data, d)));
        }
        _ => {}
    }
    // Recursion is delegated to the keystone so this walk stays total: only the
    // node kinds above carry extra EXTRACTION, never the tree shape.
    val.for_each_child(&mut |c| collect_fn_ref_literals(c, data, variables, calls, returns_fn));
}

/// Compute the set of function definitions reachable from `entry_defs` via
/// transitive calls and fn-ref literals.  Returns the full reachable set
/// including `entry_defs`.
#[must_use]
pub fn reachable_functions(data: &Data, entry_defs: &[u32]) -> HashSet<u32> {
    let mut reachable = HashSet::new();
    let mut queue: VecDeque<u32> = entry_defs.iter().copied().collect();
    // @PLN167 C3 — a function's STORE instances (`<key>@st<mask>`) are reachable
    // with it: a call through a function value reaches an instance only through its dispatch
    // arm, which names the function it copies.  Over-approximation, correctness-safe as the
    // fn-ref rules below are: it can only emit an unused instance.
    let mut instances: HashMap<(String, u16), Vec<u32>> = HashMap::new();
    let mut owning: HashMap<(String, u16), Vec<u32>> = HashMap::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        let of = if def.is_store_text_instance() {
            &mut instances
        } else if def.moved_params() != 0 {
            &mut owning
        } else {
            continue;
        };
        if let Some((base, _)) = def.name().split_once('@') {
            of.entry((base.to_string(), def.source()))
                .or_default()
                .push(d);
        }
    }
    let mut hands_over = false;
    let owned = |f: u32| {
        let def = data.def(f);
        owning
            .get(&(def.name().to_string(), def.source()))
            .cloned()
            .unwrap_or_default()
    };
    while let Some(d) = queue.pop_front() {
        if !reachable.insert(d) {
            continue;
        }
        let def = data.def(d);
        let def_body = data.body(d);
        let mut calls = HashSet::new();
        collect_calls(IrNode::Native(def_body.code()), data, &mut calls);
        // #263: a fn-ref returned as a bare d_nr is only a fn-ref literal when
        // this def's return type IS a fn-ref — otherwise an ordinary integer
        // return would be misread as a reachable fn d_nr.
        let returns_fn = matches!(def.returned(), Type::Function(..) | Type::Routine(_));
        collect_fn_ref_literals(
            def_body.code(),
            data,
            def_body.variables(),
            &mut calls,
            returns_fn,
        );
        // A reachable lambda's closure record can be released through a fn-ref that no local
        // record names, and `OpDropFnRef` dispatches to its cascade by `d_nr` (loft#1609).
        // `@C177` — a record rendered for DISPLAY calls the `operator to_text` of each type it
        // holds that has one (`@FR-F-Mode`), a call no IR node spells.  Over-approximation, as the
        // fn-ref rules are: every override, where any record is formatted.
        let format_ops = [
            data.def_nr("OpFormatDatabase"),
            data.def_nr("OpFormatStackDatabase"),
        ];
        if calls.iter().any(|c| format_ops.contains(c)) {
            calls.extend(data.render_overrides().into_iter().map(|(_, o)| o));
        }
        let record = def.closure_record();
        if record != u32::MAX {
            let cascade = data.drop_cascade_nr(record);
            if cascade != u32::MAX {
                calls.insert(cascade);
            }
        }
        if let Some(list) = instances.get(&(def.name().to_string(), def.source())) {
            calls.extend(list.iter().copied());
        }
        // `@FR-L-CapOwn` — a call that hands a closure over through a value reaches the owning
        // version of any function used as one (`variants::by_value`).
        if !hands_over
            && def_body.code().any_node(&mut |n| {
                matches!(n, Value::CallRef(_, args)
                if args.iter().any(crate::variants::by_value::is_handed))
            })
        {
            hands_over = true;
            queue.extend(reachable.iter().flat_map(|&f| owned(f)));
        }
        if hands_over {
            calls.extend(owned(d));
        }
        for c in calls {
            if !reachable.contains(&c) {
                queue.push_back(c);
            }
        }
    }
    reachable
}

/// Function names carried by MORE than one Function/Dynamic def.  Two modules
/// may export the same `pub fn` name — `Data` scopes defs by `(name, source)`,
/// but emitted Rust is one flat namespace, so such names need a disambiguated
/// identifier.
///
/// # Panics
/// When two DIFFERENT keys flatten to one Rust identifier — a compiler defect, since the
/// emitted crate would define one symbol twice.
#[must_use]
pub fn duplicate_fn_names(data: &Data) -> HashSet<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    let mut dups = HashSet::new();
    // Two DIFFERENT keys that flatten to one Rust identifier ([`rust_fn_ident`]) would be two
    // definitions under one symbol — a key keeps its readable characters (`i_15vector<text>_…`,
    // `f_10Rock#Paper_…`) and this is the one place that makes it an identifier, so it is the
    // one place that can refuse the collision.  Two definitions of the SAME key from two
    // modules are the ordinary duplicate, disambiguated below.
    let mut flat: HashMap<String, &str> = HashMap::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        if !matches!(def.def_type(), DefType::Function | DefType::Dynamic) {
            continue;
        }
        // A per-file build names every function outside the standard library by its file
        // ([`disambiguated_fn_ident`]), so only the standard library's own duplicates count:
        // a duplicate elsewhere is one this file's unit cannot see when it is built apart.
        if (!data.per_file || def.is_stdlib()) && !seen.insert(def.name()) {
            dups.insert(def.name().to_string());
        }
        let ident = rust_fn_ident(def.name());
        if let Some(prev) = flat.insert(ident.clone(), def.name()) {
            assert!(
                prev == def.name(),
                "native emission: the definitions `{prev}` and `{}` flatten to one Rust \
                 identifier `{ident}`",
                def.name()
            );
        }
    }
    dups
}

/// The function name a C identifier was made from, its file mark (`_m<8 hex>`, which
/// [`disambiguated_fn_ident`] adds in a per-file build) taken off: what a message to the
/// program's author names.  An identifier without the mark is returned whole.
#[must_use]
pub fn without_file_mark(ident: &str) -> &str {
    let Some(at) = ident.len().checked_sub(10) else {
        return ident;
    };
    let (name, mark) = ident.split_at(at);
    if mark.starts_with("_m")
        && mark[2..].bytes().all(|b| b.is_ascii_hexdigit())
        && !name.is_empty()
    {
        name
    } else {
        ident
    }
}

/// The Rust identifier emitted for function `def`.  Unique names keep their
/// bare ident (stable existing output); a name in `dups` gets a short content
/// hash of its defining FILE appended — two same-named fns can only come from
/// different files (the parser rejects an in-file redefinition), so the pair
/// (name, defining file) is unique program-wide.
///
/// That last sentence is a DEPENDENCY on the loader, not a property of this
/// function: it holds only while one file is parsed into one source — a module
/// reachable under two names and parsed twice hashes the same path for both
/// copies.  The guard is `Parser::source_loaded_from`, which is keyed on the
/// canonical path for the same reason this is (loft#1080).
#[must_use]
pub fn disambiguated_fn_ident(
    dups: &HashSet<String>,
    data: &crate::data::Data,
    def: &crate::data::Definition,
    def_body: &crate::data::Body,
) -> String {
    fn_ident(dups, data, def, def_body, data.per_file)
}

/// [`disambiguated_fn_ident`], with the per-file build's file suffix only where `per_file`.
fn fn_ident(
    dups: &HashSet<String>,
    data: &crate::data::Data,
    def: &crate::data::Definition,
    def_body: &crate::data::Body,
    per_file: bool,
) -> String {
    let name = def.name();
    // A body-less standard-library definition is never emitted: its calls link to the function
    // the runtime provides for that bare name (`c::native_c`).  A library may define a free
    // function of the same name (@C97), and only the definitions this crate EMITS share its flat
    // namespace — renaming the runtime's call left it calling a symbol
    // nothing defines.
    let runtime_provided = *def_body.code() == crate::data::Value::Null
        && crate::file_access::is_stdlib_source(def.position().file.as_str());
    // @PLN249 B10b — a per-file build compiles a file apart from the program's others, so a
    // function's name may not depend on which other files define the same name: every one
    // outside the standard library carries its file, which every program loads whole.
    let by_file = per_file && !def.is_stdlib();
    let base = if (dups.contains(name) || by_file) && !runtime_provided {
        // FNV-1a over the defining file's NAME (`source_name::name`, REPRODUCIBLE_OUTPUT.md):
        // the same in every checkout and run, and the same in a placed worker, which is handed
        // the program's roots.
        // The roots a placed worker is handed (`source_name::program_roots`), else the program's.
        let roots = crate::source_name::program_roots().unwrap_or_else(|| data.source_roots(None));
        let file = crate::source_name::name(def.position().file.as_str(), &roots);
        let mut h: u32 = 0x811c_9dc5;
        for b in file.bytes() {
            h ^= u32::from(b);
            h = h.wrapping_mul(0x0100_0193);
        }
        // C23-R7 — a function the compiler made beside a program's function of the same name
        // (`fn __lambda_main_0` beside the lambda) is told apart by its kind, not its file.
        if def.made && (by_file || data.any_source_nr(name) != u32::MAX) {
            format!("{name}_made_m{h:08x}")
        } else {
            format!("{name}_m{h:08x}")
        }
    } else {
        name.to_string()
    };
    rust_fn_ident(&base)
}

/// The function name inside an identifier [`disambiguated_fn_ident`] made: `ident` without the
/// defining file's suffix (`_m<hash>`, `_made_m<hash>`), for a message that names the function
/// as the program spells it.
#[must_use]
pub fn without_file_suffix(ident: &str) -> &str {
    let Some((head, hash)) = ident.rsplit_once("_m") else {
        return ident;
    };
    if hash.len() != 8 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return ident;
    }
    head.strip_suffix("_made").unwrap_or(head)
}

/// The identifier a LIBRARY artifact exports function `d_nr`'s bridge under
/// (`loft_shared_<this>`), given the library's export set `exports` (loft#2180).
///
/// [`disambiguated_fn_ident`] answers over the whole PROGRAM's duplicates, which is right for
/// the emitted Rust (one flat namespace) and wrong for a symbol a cached artifact carries into
/// OTHER programs: the artifact is keyed by its library and the host's type layout, not by who
/// built it, so a program that could see a second `cell` named the bridge `cell_m<hash>` and a
/// program that could not looked up `cell`, missed it, and ran the function interpreted.  The
/// export name therefore asks only the library's own exports: two of them share a name only
/// when two files of the one library define it, and then the file hash tells them apart in
/// every program alike.
#[must_use]
pub fn library_bridge_ident(data: &Data, exports: &HashSet<u32>, d_nr: u32) -> String {
    let name = data.def(d_nr).name();
    let shared = exports
        .iter()
        .filter(|&&e| data.def(e).name() == name)
        .count()
        > 1;
    let dups: HashSet<String> = if shared {
        std::iter::once(name.to_string()).collect()
    } else {
        HashSet::new()
    };
    // A per-file build's file suffix is no part of it: the artifact is built whole.
    // The library's own name leads (@C97: a library's public symbols live under its module):
    // the host looks a bridge up by name across every library it loaded, so two libraries that
    // each export `open` must not answer to one symbol (loft#2507).  `source_label` is the
    // program-independent half of `lib_ids::fn_key`, so the artifact and every program that
    // adopts it spell the same name.
    format!(
        "{}__{}",
        rust_fn_ident(&data.source_label(data.def(d_nr).source)),
        fn_ident(&dups, data, data.def(d_nr), data.body(d_nr), false)
    )
}

/// Flatten a loft def name into a valid Rust identifier.  Most names already are
/// (`n_foo`, `t_4Pair_first`), but a generic instantiated over a TUPLE carries the
/// synthetic tuple struct's schema name verbatim — `t_24__tuple<integer,integer>_first`
/// — and `<`, `>`, `,`, and spaces are not valid in a Rust identifier (#395).  Every
/// emission of a fn name (definition AND every call) routes through `fn_ident`, so
/// flattening at this one chokepoint keeps the definition and its callers in sync.
pub(crate) fn rust_fn_ident(name: &str) -> String {
    if name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return name.to_string();
    }
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// The identifier a local named `name` is emitted under: `#` (a compiler-made name) is not an
/// identifier character, so it is spelled `__`.
pub(crate) fn sanitize(name: &str) -> String {
    name.replace('#', "__")
}
