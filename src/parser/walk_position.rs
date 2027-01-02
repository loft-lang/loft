// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-I-Position`, `@FR-R-WalkPlain` — vector and slice walks follow element-shifting mutations
//! (`insert`, `remove`, `clear`, `keep_range`, `prepend`, `rotate`, and `Col-Group` sibling
//! removals), refuse visible reorders (`sort`, `sort_by`, `reverse`) that do not immediately exit
//! the walk, halt at runtime on opaque reorders, and keep the plain index step whenever no move,
//! `CallRef` or `yield` can reach the walked vector (`R-WalkPlain`).
//!
//! Runs in [`Parser::after_pass2`], after [`Parser::isolate_replaced_walk_sources`], once every
//! pass-2 body and monomorphised generic in the compilation unit exists (`@FR-F-Order`).

use super::walk_holder::HolderScope;
use super::walk_replace::{
    CAPTURE_SLOT_BIT, PlaceStep, ReplacePlace, collect_closure_builds, collect_fnref_targets,
    collect_local_links, push_unique, resolve_place_links,
};
use super::{
    Data, DefType, Function, Level, Parser, Type, Value, diagnostic_format, v_block, v_if, v_set,
};
use crate::database::{Parts, Stores};
use crate::fxhash::FxHashMap as HashMap;

type EffectMap = HashMap<u32, Vec<(u16, Vec<PlaceStep>)>>;

#[derive(Clone, Debug)]
enum VecWalkKind {
    Whole {
        vec_expr: Value,
        iter_var: u16,
        rev: bool,
    },
    Slice {
        vec_expr: Value,
        iter_var: u16,
        lo_var: u16,
        hi_var: u16,
        rev: bool,
    },
}

impl VecWalkKind {
    /// The walked vector, the index, the direction, and a slice's bound variables.
    fn parts(&self) -> (&Value, &u16, &bool, Option<(u16, u16)>) {
        match self {
            Self::Whole {
                vec_expr,
                iter_var,
                rev,
            } => (vec_expr, iter_var, rev, None),
            Self::Slice {
                vec_expr,
                iter_var,
                lo_var,
                hi_var,
                rev,
            } => (vec_expr, iter_var, rev, Some((*lo_var, *hi_var))),
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct WalkOpIds {
    begin: u32,
    vec: u32,
    step: u32,
    end: u32,
    is_last: u32,
    item_at: u32,
    lt_int: u32,
    le_int: u32,
    len_vec: u32,
    get_vn: u32,
    ref_vn: u32,
    get_v: u32,
    ref_v: u32,
    op_remove: u32,
    stage_vec_rem: u32,
    cursor_rem: u32,
}

impl WalkOpIds {
    fn lookup(data: &Data) -> Option<Self> {
        let begin = data.def_nr("OpWalkBegin");
        if begin == u32::MAX {
            return None;
        }
        Some(Self {
            begin,
            vec: data.def_nr("OpWalkVec"),
            step: data.def_nr("OpWalkStep"),
            end: data.def_nr("OpWalkEnd"),
            is_last: data.def_nr("OpWalkIsLast"),
            item_at: data.def_nr("OpWalkItemAt"),
            lt_int: data.def_nr("OpLtInt"),
            le_int: data.def_nr("OpLeInt"),
            len_vec: data.def_nr("OpLengthVector"),
            get_vn: data.def_nr("OpGetVectorNullable"),
            ref_vn: data.def_nr("OpVectorRefNullable"),
            get_v: data.def_nr("OpGetVector"),
            ref_v: data.def_nr("OpVectorRef"),
            op_remove: data.def_nr("OpRemove"),
            stage_vec_rem: data.def_nr("OpCursorStageVecRemove"),
            cursor_rem: data.def_nr("OpCursorRemove"),
        })
    }
}

struct FnWalkEnv<'a> {
    d_nr: u32,
    is_coroutine: bool,
    is_default_file: bool,
    cursor_elem_db_tp: Option<u16>,
    def_name: String,
    file: crate::lexer::FileName,
    decl_line: u32,
    links: HashMap<u16, ReplacePlace>,
    aliases: HashMap<u16, ReplacePlace>,
    fnref_targets: HashMap<u16, Vec<(u32, u16)>>,
    /// The closure records the walk's function builds, per record local the captured places by
    /// field offset, read off the same snapshot: a closure that moves a vector it captured moves
    /// the caller's place it was built from.
    clos_builds: HashMap<u16, HashMap<u16, ReplacePlace>>,
    reorder_map: &'a EffectMap,
    move_map: &'a EffectMap,
    grow_map: &'a EffectMap,
    shared_at_calls: &'a HashMap<(u32, u16, u16), &'static str>,
    /// The functions whose run may call a function value whose moves no map holds
    /// (`opaque_callers`).
    opaque_callers: &'a std::collections::HashSet<u32>,
    /// What each function does with function values (`fn_value_calls`).
    fn_values: &'a FnValueCalls,
    op_ids: WalkOpIds,
    walk_tp: Type,
    /// The function's code before the rewrite: where the holder form finds each view's
    /// definition (`walk_holder.rs`).
    code: Value,
    next_site: u16,
    diagnostics: Vec<(crate::lexer::FileName, u32, String)>,
}

/// What each function does with function values (`Parser::fn_value_calls`).
#[derive(Default)]
struct FnValueCalls {
    /// `LOFT_NO_WALK_OPAQUE_CALLEE=1`: nothing is read, and no call is opaque.
    off: bool,
    /// Per function, the parameter slots whose function it calls.
    calls_param: HashMap<u32, Vec<u16>>,
    /// Per function and parameter slot it calls itself, the place of each argument at each such
    /// call (`None`: no place this function's parameters root).
    param_calls: HashMap<(u32, u16), Vec<Vec<Option<ReplacePlace>>>>,
    /// The functions that call a value no bind resolves and no parameter holds.
    opaque: std::collections::HashSet<u32>,
    /// Per function, each call it makes: the callee and each argument read as a function value.
    calls: Vec<(u32, Vec<(u32, Vec<FnArg>)>)>,
}

/// An argument read as a function value.
#[derive(Clone)]
enum FnArg {
    /// The caller's own parameter in this slot.
    Param(u16),
    /// The functions, each with its closure record, the caller's binds resolve it to.
    Targets(Vec<(u32, u16)>),
    /// Anything else: a field, a call's answer — or no function value at all, which only a slot
    /// its callee calls ever asks about.
    Other,
}

/// `a` read as a function value: a lambda or a named function handed in place (through the
/// block that builds a closure record), a local the binds resolve, or the caller's parameter.
fn fn_arg(
    a: &Value,
    targets: &HashMap<u16, Vec<(u32, u16)>>,
    slot_of: &impl Fn(u16) -> Option<u16>,
) -> FnArg {
    let mut v = a.unspan();
    while let Value::Block(b) = v {
        match b.operators.last() {
            Some(l) => v = l.unspan(),
            None => break,
        }
    }
    match v {
        Value::FnRef(d, c, _) => {
            u32::try_from(*d).map_or(FnArg::Other, |d| FnArg::Targets(vec![(d, *c)]))
        }
        Value::FnRefDnr(d) => FnArg::Targets(vec![(u32::from(*d), u16::MAX)]),
        Value::Int(d) => {
            u32::try_from(*d).map_or(FnArg::Other, |d| FnArg::Targets(vec![(d, u16::MAX)]))
        }
        Value::Var(x) => match targets.get(x) {
            Some(t) if !t.is_empty() => FnArg::Targets(t.clone()),
            _ => slot_of(*x).map_or(FnArg::Other, FnArg::Param),
        },
        _ => FnArg::Other,
    }
}

/// The integer literals `value` answers with, each arm of a choice and the end of a block
/// included, added to `numbers` by address.  What is none of these answers no literal here, and
/// one met there keeps counting as a function value.
fn note_numbers(value: &Value, numbers: &mut std::collections::HashSet<*const Value>) {
    match value.unspan() {
        found @ Value::Int(_) => {
            numbers.insert(std::ptr::from_ref(found));
        }
        Value::If(_, yes, no) => {
            note_numbers(yes, numbers);
            note_numbers(no, numbers);
        }
        Value::Block(bl) => {
            if let Some(last) = bl.operators.last() {
                note_numbers(last, numbers);
            }
        }
        _ => {}
    }
}

impl Parser {
    /// The element type of the vector a stdlib cursor coroutine (`___cursor_vector`,
    /// `___cursor_slice`) walks, read off its first argument; `None` for any other function.
    fn cursor_elem_db_tp(&mut self, d_nr: u32, is_coroutine: bool, def_name: &str) -> Option<u16> {
        let def_body = self.data.body(d_nr);
        // `@FR-R-CursorPlain` — the plain twin notes nothing: no holder of its cursor can
        // remove an item.
        if !is_coroutine
            || def_name.ends_with("_plain")
            || !(def_name.contains("___cursor_vector") || def_name.contains("___cursor_slice"))
        {
            return None;
        }
        let &v_arg = def_body.variables.arguments().first()?;
        let Type::Vector(vtp, _) = def_body.variables.tp(v_arg).peel_link().base().clone() else {
            return None;
        };
        let vec_tp = self.data.type_def_nr(&vtp);
        Some(
            self.data
                .vector_element_type(&vtp, &mut self.database)
                .unwrap_or_else(|| {
                    if vec_tp == u32::MAX {
                        u16::MAX
                    } else {
                        self.data.def(vec_tp).known_type()
                    }
                }),
        )
    }

    /// `@C195`, `@FR-R-WalkPlain` — decide each vector and slice walk's form after pass 2: the
    /// plain step where no move can reach it, the fix-ups beside the moves its own body or its
    /// holder makes, and the active-walk table for every walk the compiler cannot prove one of
    /// those for (a callee's move, a function value, recursion, a generator, a cursor leaving
    /// its frame, two parameters a call may hand one store).
    #[expect(
        clippy::too_many_lines,
        reason = "one pass over the functions: what each walk needs is gathered beside its rewrite"
    )]
    pub(crate) fn register_moved_vector_walks(&mut self) {
        let Some(op_ids) = WalkOpIds::lookup(&self.data) else {
            return;
        };
        self.inject_stdlib_sort_reorder_guards();
        let fn_values = self.fn_value_calls();
        let (reorder_map, move_map, grow_map) =
            self.build_vector_effect_maps(op_ids, &fn_values, None);
        let shared_at_calls = self.param_pairs_shared_at_calls();
        let opaque_callers = Self::opaque_callers(&fn_values);
        // What one file asks another's functions is answered from these, also where no header is written.
        if self.data.per_file {
            self.data.walk_effects = self.effect_texts(op_ids, &fn_values, &opaque_callers);
        }
        self.follow_walks_from_here();
        self.declare_asked_forms();
        let walk_tp = self.data.def(op_ids.begin).returned.clone();

        let def_count = self.data.definitions();
        let mut all_diags: Vec<(crate::lexer::FileName, u32, String)> = Vec::new();

        for d_nr in 0..def_count {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function)
                || self.data.body(d_nr).variables.done
            {
                continue;
            }
            if matches!(self.data.body(d_nr).code.unspan(), Value::Null) {
                continue;
            }
            crate::data::checkpoint_def("parse/moved-vector-walks", &self.data, d_nr);
            self.follow_for(d_nr);
            // Stdlib `sort` and `sort_by` copy keys / elements into temporary vectors and write
            // `self` only after those walks complete; `inject_stdlib_sort_reorder_guards` already
            // guards `self` at entry.
            if is_stdlib_sort_fn(&self.data, d_nr) {
                continue;
            }

            let code_snapshot = self.data.bodies[d_nr as usize].code.clone();
            let links = collect_local_links(&code_snapshot, &self.data.body(d_nr).variables, self);
            let aliases =
                collect_local_source_aliases(&code_snapshot, &self.data.body(d_nr).variables, self);
            let fnref_targets = collect_fnref_targets(&code_snapshot);
            // `LOFT_NO_WALK_CLOSURE_BUILDS=1` reads them off the emptied definition, as none.
            let clos_builds =
                if crate::env_once!(std::env::var_os("LOFT_NO_WALK_CLOSURE_BUILDS").is_some()) {
                    HashMap::default()
                } else {
                    collect_closure_builds(
                        &code_snapshot,
                        &self.data.body(d_nr).variables,
                        &self.data,
                        self,
                    )
                };
            let def = self.data.def(d_nr);
            let is_coroutine = matches!(def.returned.base(), Type::Iterator(..));
            let file_str = def.position.file.as_str();
            let is_default_file = file_str.starts_with("default/")
                || file_str.starts_with("default\\")
                || file_str.contains("/default/")
                || file_str.contains("\\default\\");
            let def_name = def.name().to_string();
            let cursor_elem_db_tp = self.cursor_elem_db_tp(d_nr, is_coroutine, &def_name);
            let def = self.data.def(d_nr);
            let mut env = FnWalkEnv {
                d_nr,
                is_coroutine,
                is_default_file,
                cursor_elem_db_tp,
                def_name,
                file: def.position.file,
                decl_line: def.position.line,
                links,
                aliases,
                fnref_targets,
                clos_builds,
                reorder_map: &reorder_map,
                move_map: &move_map,
                grow_map: &grow_map,
                shared_at_calls: &shared_at_calls,
                opaque_callers: &opaque_callers,
                fn_values: &fn_values,
                op_ids,
                walk_tp: walk_tp.clone(),
                code: code_snapshot,
                next_site: 1,
                diagnostics: Vec::new(),
            };

            let saved_ctx = self.context;
            std::mem::swap(
                &mut self.vars,
                &mut self.data.bodies[d_nr as usize].variables,
            );
            self.context = d_nr;
            let mut code =
                std::mem::replace(&mut self.data.bodies[d_nr as usize].code, Value::Null);
            let scope = match code.unspan() {
                Value::Block(b) => b.scope,
                _ => 0,
            };
            self.rewrite_walks_in_value(&mut code, scope, env.decl_line, &mut env);
            self.data.bodies[d_nr as usize].code = code;
            std::mem::swap(
                &mut self.vars,
                &mut self.data.bodies[d_nr as usize].variables,
            );
            self.context = saved_ctx;
            all_diags.extend(env.diagnostics);
        }
        self.make_shared_link_forms();
        self.follow_marked_calls();
        if !self.follow_writes_from_here() {
            // What is refused is known when the other files have answered: this one is built
            // again then.
            return;
        }

        for (file, line, msg) in all_diags {
            let pos = crate::lexer::Position { file, line, pos: 1 };
            diagnostic_at!(self.lexer, &pos, Level::Error, "{msg}");
        }
    }

    /// Prepend `OpWalkReordered(self)` to monomorphised stdlib `sort<T>` and `sort_by<T, K>`
    /// definitions (`default/01_code.loft`), which merge-sort via element reads/writes rather than
    /// calling `OpSortVector`.
    fn inject_stdlib_sort_reorder_guards(&mut self) {
        let op_reordered = self.data.def_nr("OpWalkReordered");
        if op_reordered == u32::MAX {
            return;
        }
        let def_count = self.data.definitions();
        for d_nr in 0..def_count {
            if !is_stdlib_sort_fn(&self.data, d_nr) || self.data.body(d_nr).variables.done {
                continue;
            }
            let Some(&self_var) = self.data.body(d_nr).variables.arguments().first() else {
                continue;
            };
            let guard = Value::Call(op_reordered, vec![Value::Var(self_var)]);
            let code = &mut self.data.bodies[d_nr as usize].code;
            prepend_stmt_once(code, guard, op_reordered);
        }
    }

    /// What an argument that names no place is, for the report of
    /// [`Self::param_pairs_shared_at_calls`]: the first of the two that is none.
    fn unplaced_argument(&self, a: &Value, b: &Value) -> &'static str {
        let kind = |v: &Value| match v.unspan() {
            _ if self.replace_place_of(v).is_some() => None,
            Value::Null => Some("no place: null"),
            Value::Call(c, _) if self.data.def(*c).name().starts_with("Op") => {
                Some("no place: an operator's result")
            }
            Value::Call(c, _) if matches!(self.data.body(*c).code.unspan(), Value::Null) => {
                Some("no place: a native call's result")
            }
            Value::Call(_, _) => Some("no place: a call's result"),
            Value::Block(_) | Value::Insert(_) => Some("no place: a built value"),
            Value::If(_, _, _) => Some("no place: a choice"),
            _ => Some("no place: another expression"),
        };
        match (kind(a), kind(b)) {
            (Some("no place: null"), _) | (_, Some("no place: null")) => "no place: null",
            (Some(k), _) | (None, Some(k)) => k,
            (None, None) => "no place: another expression",
        }
    }

    /// @PLN241 P1a, the measure (`p1a-apart-at-the-calls.md`) — one call's two arguments,
    /// handed to parameters that may share a store by type.  `Err` names why the call does
    /// not show them apart; `Ok` holds the pairs of the CALLER's parameters the answer rests
    /// on: the arguments are rooted at variables of the caller with no dependency between
    /// them, and two of those that are its own parameters are apart only if its calls say so.
    fn arguments_apart(
        &self,
        caller: u32,
        (a, b): (&Value, &Value),
        links: &HashMap<u16, ReplacePlace>,
        aliases: &HashMap<u16, ReplacePlace>,
        var_holds_ref: &mut HashMap<u16, bool>,
        caller_sharing: &mut HashMap<u16, Vec<u16>>,
    ) -> Result<Vec<(u16, u16)>, &'static str> {
        let vars = &self.data.body(caller).variables;
        // @PLN241 P1d — a choice is apart when each of its arms is.
        for (choice, other, swap) in [(a, b, false), (b, a, true)] {
            if let Some(arms) = choice_arms(choice) {
                let mut rests_on = Vec::new();
                for arm in &arms {
                    let pair = if swap { (other, arm) } else { (arm, other) };
                    rests_on.extend(self.arguments_apart(
                        caller,
                        pair,
                        links,
                        aliases,
                        var_holds_ref,
                        caller_sharing,
                    )?);
                }
                return Ok(rests_on);
            }
        }
        let root = |v: &Value| {
            self.replace_place_of(v)
                .map(|raw| resolve_full_place(&raw, links, aliases).root)
                .or_else(|| self.result_buffer_root(v, links, aliases))
                .or_else(|| self.built_value_root(caller, v, links, aliases))
        };
        let (Some(ra), Some(rb)) = (root(a), root(b)) else {
            let why = self.unplaced_argument(a, b);
            // Null is no store.
            return if why == "no place: null" {
                Ok(Vec::new())
            } else {
                Err(why)
            };
        };
        let (Some(ba), Some(bb)) = (store_bases(vars, ra), store_bases(vars, rb)) else {
            return Err("dependencies too deep");
        };
        // A stored reference points into a store no dependency of its variable names.
        if ba.iter().chain(&bb).chain([&ra, &rb]).any(|v| {
            *var_holds_ref
                .entry(*v)
                .or_insert_with(|| crate::data::type_holds_stored_ref(&self.data, vars.tp(*v)))
        }) {
            return Err("an argument holds a stored reference");
        }
        if ba.iter().any(|v| bb.contains(v)) {
            // @PLN241 P1d — two places in one value are apart where they read different
            // fields of one record: neither holds the other.
            if self.places_part(vars, a, b, links, aliases) {
                return Ok(Vec::new());
            }
            return Err("both arguments rooted at one variable");
        }
        let mut rests_on = Vec::new();
        for p in &ba {
            for q in &bb {
                if vars.is_argument(*p)
                    && vars.is_argument(*q)
                    && caller_sharing
                        .entry(*p)
                        .or_insert_with(|| {
                            crate::data::store_sharing_params(&self.data, caller, *p)
                        })
                        .contains(q)
                {
                    rests_on.push((*p.min(q), *p.max(q)));
                }
            }
        }
        Ok(rests_on)
    }

    /// @PLN241 P1d — do `a` and `b` name parts of one value that neither holds: rooted at one
    /// variable, with steps alike up to a record whose two different fields they then read?
    /// Each field is its own storage (a vector field its own record), so nothing moved under
    /// one is under the other.  The record must be a plain struct: the fields of a
    /// struct-enum's variants lie over one another, and a linked keyed group's members view
    /// one record set (`@FR-Col-Group`), so either answers `false`, as do a place one of them
    /// is a prefix of, an element read on both sides (two indices may be one), and any
    /// argument without a place of its own.  `LOFT_NO_WALK_APART_PARTS=1` answers `false`.
    fn places_part(
        &self,
        vars: &Function,
        a: &Value,
        b: &Value,
        links: &HashMap<u16, ReplacePlace>,
        aliases: &HashMap<u16, ReplacePlace>,
    ) -> bool {
        if crate::env_once!(std::env::var("LOFT_NO_WALK_APART_PARTS").is_ok_and(|v| v != "0")) {
            return false;
        }
        // The places as the call writes them, when they share a root there: their record is
        // typed through the variables the call names.  Otherwise through every alias.
        let written = |v: &Value| {
            self.replace_place_in(vars, v)
                .map(|raw| resolve_place_links(&raw, links))
        };
        let full = |v: &Value| {
            self.replace_place_in(vars, v)
                .map(|raw| resolve_full_place(&raw, links, aliases))
        };
        let (pa, pb) = match (written(a), written(b)) {
            (Some(x), Some(y)) if x.root == y.root => (x, y),
            _ => match (full(a), full(b)) {
                (Some(x), Some(y)) if x.root == y.root => (x, y),
                _ => return false,
            },
        };
        let k = pa
            .steps
            .iter()
            .zip(&pb.steps)
            .take_while(|(x, y)| x == y)
            .count();
        let (Some(sa), Some(sb)) = (pa.steps.get(k), pb.steps.get(k)) else {
            return false;
        };
        if !matches!(sa, PlaceStep::Field { .. }) || !matches!(sb, PlaceStep::Field { .. }) {
            return false;
        }
        let one = |s: &PlaceStep| ReplacePlace {
            root: pa.root,
            steps: vec![s.clone()],
            binds_link: false,
        };
        if one(sa).replaces(&one(sb), &self.database) || one(sb).replaces(&one(sa), &self.database)
        {
            return false;
        }
        let record = ReplacePlace {
            root: pa.root,
            steps: pa.steps[..k].to_vec(),
            binds_link: false,
        };
        self.place_types_in(vars, &record)
            .is_some_and(|tps| !tps.is_empty() && tps.iter().all(|t| self.is_plain_struct(t)))
    }

    /// Is `t` a reference to a struct record: a `struct`, not an enum's variant?
    fn is_plain_struct(&self, t: &Type) -> bool {
        let Type::Reference(d, _) = t.peel_link() else {
            return false;
        };
        let d = *d;
        matches!(self.data.def(d).def_type, DefType::Struct)
            && matches!(
                self.database
                    .types
                    .get(usize::from(self.data.def(d).known_type()))
                    .map(|k| &k.parts),
                Some(Parts::Struct(_))
            )
    }

    /// @PLN241 P1a — where a call's result lives when the callee delivers it through a hidden
    /// return buffer: the store of the place the caller hands as that buffer, so the result
    /// is apart from everything that place is apart from.  A callee that returns a place
    /// (`-> &`) has no buffer and answers `None`, as does an argument that is no call:
    /// both stay unplaced, the refusing direction.  `LOFT_NO_WALK_APART_RESULT=1` answers
    /// `None` for every call.
    fn result_buffer_root(
        &self,
        v: &Value,
        links: &HashMap<u16, ReplacePlace>,
        aliases: &HashMap<u16, ReplacePlace>,
    ) -> Option<u16> {
        if crate::env_once!(std::env::var("LOFT_NO_WALK_APART_RESULT").is_ok_and(|v| v != "0")) {
            return None;
        }
        let Value::Call(d, args) = v.unspan() else {
            return None;
        };
        let at = self.data.def(*d).hidden_return_buffer_attr()?;
        let raw = self.replace_place_of(args.get(at)?)?;
        Some(resolve_full_place(&raw, links, aliases).root)
    }

    /// @PLN241 P1a — where a block's value lives: where the place it ends in is rooted, as
    /// for that place handed alone.  A base of that place is either a store the block opens
    /// (`OpDatabase` on a variable of the block: a built record or vector, new at this
    /// argument, so no other argument is rooted at it) or a variable from outside the block
    /// (the null check of `x!` ends in its operand's place).  A variable the block sets and
    /// does not open is a temporary whose store no dependency may name, so the block answers
    /// `None`, the refusing direction, as it does when it ends in no place.  What the value
    /// holds that points elsewhere is a stored reference, which `arguments_apart` refuses by
    /// the root's type.  `LOFT_NO_WALK_APART_BUILT=1` answers `None` for every block.
    fn built_value_root(
        &self,
        caller: u32,
        v: &Value,
        links: &HashMap<u16, ReplacePlace>,
        aliases: &HashMap<u16, ReplacePlace>,
    ) -> Option<u16> {
        if crate::env_once!(std::env::var("LOFT_NO_WALK_APART_BUILT").is_ok_and(|v| v != "0")) {
            return None;
        }
        let Value::Block(b) = v.unspan() else {
            return None;
        };
        let (tail, ops) = b.operators.split_last()?;
        let raw = self.replace_place_of(tail)?;
        let root = resolve_full_place(&raw, links, aliases).root;
        let vars = &self.data.body(caller).variables;
        let opened = |s: u16| {
            ops.iter().any(|op| {
                matches!(op.unspan(), Value::Call(d, a)
                    if self.data.def(*d).name() == "OpDatabase"
                        && matches!(a.first().map(Value::unspan), Some(Value::Var(x)) if *x == s))
            })
        };
        let set_here = |s: u16| {
            ops.iter()
                .any(|op| op.any_node(&mut |n| matches!(n, Value::Set(x, _) if *x == s)))
        };
        let bases = store_bases(vars, root)?;
        (!bases.is_empty() && bases.iter().all(|s| opened(*s) || !set_here(*s))).then_some(root)
    }

    /// @PLN241 P1a — may a call this compilation does not hold reach `d`?  The standard
    /// library and a library package (a `loft.toml` above its file) are each built as a unit
    /// of their own, parsed without the program (`native_artifact::parse_library_alone`,
    /// `compiled_stdlib`), and that unit serves every program: what one program's calls show
    /// is not a fact of it.  A library's surface is its `pub` items (`parser::visibility`
    /// refuses a reach past it), so a function that is not `pub` is called from its own
    /// package only, and every such call is in any compilation that holds the package.  The
    /// entry file is the program's own, whatever lies above it.
    fn callable_from_outside(
        &self,
        d: u32,
        manifest_dirs: &mut HashMap<std::path::PathBuf, bool>,
    ) -> bool {
        let def = self.data.def(d);
        match def.source() {
            crate::data::STD_SOURCE => true,
            crate::data::MAIN_SOURCE => false,
            _ => {
                if !def.pub_visible {
                    return false;
                }
                let mut dir = crate::file_access::parent(def.position().file.as_str());
                let mut walked = Vec::new();
                let mut found = false;
                while let Some(at) = dir {
                    if let Some(known) = manifest_dirs.get(&at) {
                        found = *known;
                        break;
                    }
                    if crate::file_access::exists(at.join("loft.toml")) {
                        found = true;
                        walked.push(at);
                        break;
                    }
                    dir = crate::file_access::parent(&at);
                    walked.push(at);
                }
                for at in walked {
                    manifest_dirs.insert(at, found);
                }
                found
            }
        }
    }

    /// @PLN241 P1a, the measure — the pairs of heap parameters that some call does NOT show
    /// apart ([`Self::arguments_apart`]), each with the first reason found.  A pair that is
    /// absent is shown apart at every call that can reach the function.  The decline census
    /// lists them under `R-WalkPlain/apart-at-calls`.
    #[expect(
        clippy::too_many_lines,
        reason = "one walk over every call site, its cases sharing the pair table"
    )]
    fn param_pairs_shared_at_calls(&self) -> HashMap<(u32, u16, u16), &'static str> {
        let mut shared: HashMap<(u32, u16, u16), &'static str> = HashMap::default();
        // (callee, i, j) holds when (caller, p, q) does.
        let mut needs: Vec<((u32, u16, u16), (u32, u16, u16))> = Vec::new();
        let is_user_fn = |d: u32| {
            (d as usize) < self.data.definitions.len()
                && matches!(self.data.def(d).def_type, DefType::Function)
                && !matches!(self.data.body(d).code.unspan(), Value::Null)
        };
        let mut pairs_memo: HashMap<(u32, u16), Vec<(u16, u16)>> = HashMap::default();
        let pairs_of = |memo: &mut HashMap<(u32, u16), Vec<(u16, u16)>>,
                        d: u32,
                        count: u16|
         -> Vec<(u16, u16)> {
            memo.entry((d, count))
                .or_insert_with(|| {
                    (0..count)
                        .flat_map(|i| {
                            crate::data::store_sharing_params(&self.data, d, i)
                                .into_iter()
                                .filter(move |j| *j > i && *j < count)
                                .map(move |j| (i, j))
                        })
                        .collect()
                })
                .clone()
        };
        // A unit built without the program that calls it holds no call of its surface.
        let mut manifest_dirs: HashMap<std::path::PathBuf, bool> = HashMap::default();
        for d in 0..self.data.definitions() {
            if is_user_fn(d) && self.callable_from_outside(d, &mut manifest_dirs) {
                let count = u16::try_from(self.data.def(d).attributes.len()).unwrap_or(0);
                for (i, j) in pairs_of(&mut pairs_memo, d, count) {
                    shared
                        .entry((d, i, j))
                        .or_insert("callable from outside the unit it is built in");
                }
            }
        }
        let mut called: std::collections::HashSet<u32> = std::collections::HashSet::new();
        // An integer in a slot of type `integer` is a number, never a function: a function value's
        // slot has a function type.  `x!` hands its line to `n_panic` and `cap = 4096` binds a
        // size, and one that equals a function's number would otherwise mark that function taken
        // as a value (`@FR-R-WalkPlain`).  One set for the whole pass, cleared per caller, so it
        // allocates only as it grows.
        let mut numbers: std::collections::HashSet<*const Value> = std::collections::HashSet::new();
        for caller in 0..self.data.definitions() {
            if !is_user_fn(caller) {
                continue;
            }
            crate::data::checkpoint_def("parse/walk-shared-pairs", &self.data, caller);
            let def = self.data.def(caller);
            let def_body = self.data.body(caller);
            numbers.clear();
            let is_number = |tp: &Type| matches!(tp.base(), Type::Integer(_));
            let answers_number = is_number(&def.returned);
            if answers_number {
                note_numbers(&def_body.code, &mut numbers);
            }
            def_body.code.walk(&mut |n| match n {
                Value::Call(d, args) => {
                    called.insert(*d);
                    for (a, p) in args.iter().zip(&self.data.def(*d).attributes) {
                        if is_number(&p.typedef) {
                            note_numbers(a, &mut numbers);
                        }
                    }
                }
                Value::Set(v, inner) if is_number(def_body.variables.tp(*v)) => {
                    note_numbers(inner, &mut numbers);
                }
                Value::Return(inner) if answers_number => note_numbers(inner, &mut numbers),
                Value::Block(bl) if is_number(&bl.result) => note_numbers(n, &mut numbers),
                _ => {}
            });
            let links = collect_local_links(&def_body.code, &def_body.variables, self);
            let aliases = collect_local_source_aliases(&def_body.code, &def_body.variables, self);
            let mut var_holds_ref: HashMap<u16, bool> = HashMap::default();
            let mut caller_sharing: HashMap<u16, Vec<u16>> = HashMap::default();
            def_body.code.walk(&mut |n| match n {
                // A function value is a `FnRef`, or its definition number as a plain integer
                // (`g = f`, a field, an argument).  An integer that happens to be a
                // function's number counts too, the refusing direction, except where a slot of
                // type `integer` receives it (`numbers` above).
                Value::FnRef(_, _, _) | Value::FnRefDnr(_) | Value::Int(_) => {
                    let d = match n {
                        Value::FnRef(d, _, _) => u32::try_from(*d).ok(),
                        Value::FnRefDnr(d) => Some(u32::from(*d)),
                        Value::Int(_) if numbers.contains(&std::ptr::from_ref(n)) => None,
                        Value::Int(d) => u32::try_from(*d).ok(),
                        _ => None,
                    };
                    if let Some(d) = d
                        && is_user_fn(d)
                    {
                        let count = u16::try_from(self.data.def(d).attributes.len()).unwrap_or(0);
                        for (i, j) in pairs_of(&mut pairs_memo, d, count) {
                            shared.entry((d, i, j)).or_insert("taken as a value");
                        }
                    }
                }
                Value::Call(d, args) if is_user_fn(*d) => {
                    for (i, j) in
                        pairs_of(&mut pairs_memo, *d, u16::try_from(args.len()).unwrap_or(0))
                    {
                        let pair = (&args[usize::from(i)], &args[usize::from(j)]);
                        match self.arguments_apart(
                            caller,
                            pair,
                            &links,
                            &aliases,
                            &mut var_holds_ref,
                            &mut caller_sharing,
                        ) {
                            Err(why) => {
                                shared.entry((*d, i, j)).or_insert(why);
                            }
                            Ok(rests_on) => {
                                for (p, q) in rests_on {
                                    needs.push(((*d, i, j), (caller, p, q)));
                                }
                            }
                        }
                    }
                }
                _ => {}
            });
        }
        // What runs a function no call names (a harness, an entry point) is not in view.
        for d in 0..self.data.definitions() {
            if is_user_fn(d) && !called.contains(&d) {
                let count = u16::try_from(self.data.def(d).attributes.len()).unwrap_or(0);
                for (i, j) in pairs_of(&mut pairs_memo, d, count) {
                    shared.entry((d, i, j)).or_insert("no call names it");
                }
            }
        }
        self.settle_shared_pairs(shared, &needs)
    }

    /// A pair whose calls rest on a caller's own pair (C2) is shared when that pair is; the
    /// result goes to the decline census when one is asked for.
    fn settle_shared_pairs(
        &self,
        mut shared: HashMap<(u32, u16, u16), &'static str>,
        needs: &[((u32, u16, u16), (u32, u16, u16))],
    ) -> HashMap<(u32, u16, u16), &'static str> {
        loop {
            let before = shared.len();
            for (key, on) in needs {
                if shared.contains_key(on) {
                    shared
                        .entry(*key)
                        .or_insert("the caller's own parameters are not shown apart");
                }
            }
            if shared.len() == before {
                break;
            }
        }
        if crate::rewrite_census::declines_wanted() {
            for ((d, i, j), why) in &shared {
                let site = format!("{i},{j}@{d}");
                let name = self.data.def(*d).name();
                crate::rewrite_census::declined_in("R-WalkPlain/apart-at-calls", name, &site, why);
            }
        }
        shared
    }

    /// Has function `d` a parameter that holds a function?
    fn takes_fn_value(&self, d: u32) -> bool {
        self.data
            .def(d)
            .attributes
            .iter()
            .any(|a| matches!(a.typedef.peel_link().base(), Type::Function(..)))
    }

    /// `@FR-I-Position` — what each function does with function values (`FnValueCalls`):
    /// the parameter slots whose function it calls, itself or by handing it to a function that
    /// calls that slot, and whether it calls a value no bind resolves and no parameter holds.
    fn fn_value_calls(&self) -> FnValueCalls {
        let mut out = FnValueCalls::default();
        if crate::env_once!(std::env::var_os("LOFT_NO_WALK_OPAQUE_CALLEE").is_some()) {
            out.off = true;
            return out;
        }
        for d_nr in 0..self.data.definitions() {
            let def = self.data.def(d_nr);
            let def_body = self.data.body(d_nr);
            if !matches!(def.def_type, DefType::Function)
                || matches!(def_body.code.unspan(), Value::Null)
            {
                continue;
            }
            let targets = collect_fnref_targets(&def_body.code);
            let params = def_body.variables.arguments();
            let slot_of = |v: u16| {
                params
                    .iter()
                    .position(|&a| a == v)
                    .and_then(|p| u16::try_from(p).ok())
            };
            let mut own = Vec::new();
            let mut opaque = false;
            let mut calls = Vec::new();
            def_body.code.walk(&mut |n| match n {
                // Only an argument in a slot its callee calls is ever asked about, and such a slot
                // holds a function.
                Value::Call(d, args) => calls.push((
                    *d,
                    if self.takes_fn_value(*d) {
                        args.iter().map(|a| fn_arg(a, &targets, &slot_of)).collect()
                    } else {
                        Vec::new()
                    },
                )),
                Value::CallRef(fv, args) => match (targets.get(fv), slot_of(*fv)) {
                    (Some(t), _) if !t.is_empty() => {
                        calls.extend(t.iter().map(|(d, _)| (*d, Vec::new())));
                    }
                    (_, Some(slot)) => {
                        push_unique(&mut own, slot);
                        let places = args
                            .iter()
                            .map(|a| {
                                self.replace_place_in(&def_body.variables, a)
                                    .filter(|p| def_body.variables.is_argument(p.root))
                            })
                            .collect();
                        out.param_calls
                            .entry((d_nr, slot))
                            .or_default()
                            .push(places);
                    }
                    _ => opaque = true,
                },
                _ => {}
            });
            if opaque {
                out.opaque.insert(d_nr);
            }
            if !own.is_empty() {
                out.calls_param.insert(d_nr, own);
            }
            out.calls.push((d_nr, calls));
        }
        self.placed_fn_value_calls(&mut out);
        // A function handing its own parameter to a slot its callee calls calls that slot too,
        // and one handing a value of no known function there calls what it cannot see.
        let mut changed = true;
        while changed {
            changed = false;
            for (d_nr, calls) in &out.calls {
                for (callee, args) in calls {
                    let Some(slots) = out.calls_param.get(callee).cloned() else {
                        continue;
                    };
                    for k in slots {
                        match args.get(usize::from(k)) {
                            Some(FnArg::Param(s)) => {
                                let own = out.calls_param.entry(*d_nr).or_default();
                                if !own.contains(s) {
                                    own.push(*s);
                                    changed = true;
                                }
                            }
                            Some(FnArg::Targets(_)) => {}
                            _ => changed |= out.opaque.insert(*d_nr),
                        }
                    }
                }
            }
        }
        out
    }

    /// A callee placed from its header answers what it does with the function values handed
    /// to it from the header (the `c`, `p` and `o` tokens of [`FACT_WALK_EFFECTS`]).
    fn placed_fn_value_calls(&self, out: &mut FnValueCalls) {
        for d_nr in 0..self.data.definitions() {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function)
                || !matches!(self.data.body(d_nr).code.unspan(), Value::Null)
            {
                continue;
            }
            let Some(Some(text)) =
                crate::scopes::placed_fact(&self.data, d_nr, crate::scopes::FACT_WALK_EFFECTS)
            else {
                continue;
            };
            let params = self.data.body(d_nr).variables.arguments();
            for tok in text.split(' ') {
                let (head, rest) = tok.split_once('=').unwrap_or((tok, ""));
                let slot = head.get(1..).and_then(|n| n.parse::<u16>().ok());
                match (head.as_bytes().first(), slot) {
                    (Some(b'o'), _) => {
                        out.opaque.insert(d_nr);
                    }
                    (Some(b'c'), Some(k)) => {
                        push_unique(out.calls_param.entry(d_nr).or_default(), k);
                    }
                    (Some(b'p'), Some(k)) => {
                        let call = rest
                            .split(',')
                            .filter(|a| !a.is_empty())
                            .map(|a| {
                                let (pos, steps) = a.split_once(':')?;
                                let root = *params.get(pos.parse::<usize>().ok()?)?;
                                Some(ReplacePlace {
                                    root,
                                    steps: self.steps_of(steps),
                                    binds_link: false,
                                })
                            })
                            .collect();
                        out.param_calls.entry((d_nr, k)).or_default().push(call);
                    }
                    _ => {}
                }
            }
        }
    }

    /// `@FR-I-Position` — the functions whose run may call a function value whose moves no map
    /// holds: one that calls a value no bind resolves and no parameter holds, and every function
    /// that calls one of these, directly, through a function value, or by handing it to a slot
    /// its callee calls.  A function value handed in and called is mapped where it is handed
    /// (`collect_call_effects`).  A walk whose body calls one keeps the table, as a walk
    /// whose own body calls an unresolved value does (`callref_can_reach_source`).
    /// `LOFT_NO_WALK_OPAQUE_CALLEE=1` reads none.
    fn opaque_callers(fvc: &FnValueCalls) -> std::collections::HashSet<u32> {
        let mut out = fvc.opaque.clone();
        if fvc.off {
            return out;
        }
        let mut changed = true;
        while changed {
            changed = false;
            for (d_nr, calls) in &fvc.calls {
                if out.contains(d_nr) {
                    continue;
                }
                let reaches = calls.iter().any(|(callee, args)| {
                    out.contains(callee)
                        || fvc.calls_param.get(callee).into_iter().flatten().any(|k| {
                            matches!(args.get(usize::from(*k)), Some(FnArg::Targets(ts))
                                if ts.iter().any(|(t, _)| out.contains(t)))
                        })
                });
                if reaches {
                    out.insert(*d_nr);
                    changed = true;
                }
            }
        }
        out
    }

    /// `@FR-R-WalkPlain` (@PLN249 B10) — what each function here reorders, moves and grows
    /// through its parameters, as a header carries it ([`FACT_WALK_EFFECTS`]): kept to
    /// [`FACT_STEPS`] deep, so a reader cuts it to its own depth as its own body would have been
    /// cut.  A caller built apart seeds its maps with these for a callee placed from its
    /// header, whose body it does not have: without them a walk over a vector the callee
    /// moves would keep its plain index step.  Beside them, what it does with the function
    /// values handed to it ([`FnValueCalls`]): `c<slot>` for each parameter whose function it
    /// calls, `p<slot>=<arguments>` for each such call of its own, every argument the
    /// parameter position and steps of the place it hands (`-`: none), and `o` when it may
    /// call a function value whose moves no map holds ([`Self::opaque_callers`]).
    fn effect_texts(
        &self,
        op_ids: WalkOpIds,
        fn_values: &FnValueCalls,
        opaque_callers: &std::collections::HashSet<u32>,
    ) -> std::collections::HashMap<u32, String> {
        let maps = self.build_vector_effect_maps(op_ids, fn_values, Some(FACT_STEPS));
        let mut texts: HashMap<u32, Vec<String>> = HashMap::default();
        for (d, slots) in &fn_values.calls_param {
            for k in slots {
                texts.entry(*d).or_default().push(format!("c{k}"));
            }
        }
        for ((d, k), calls) in &fn_values.param_calls {
            let params = self.data.body(*d).variables.arguments();
            for call in calls {
                let args: Vec<String> = call
                    .iter()
                    .map(|a| {
                        a.as_ref()
                            .and_then(|p| {
                                let pos = params.iter().position(|&v| v == p.root)?;
                                Some(format!("{pos}:{}", self.steps_text(&p.steps)))
                            })
                            .unwrap_or_else(|| "-".to_string())
                    })
                    .collect();
                texts
                    .entry(*d)
                    .or_default()
                    .push(format!("p{k}={}", args.join(",")));
            }
        }
        if !fn_values.off {
            for d in opaque_callers {
                texts.entry(*d).or_default().push("o".to_string());
            }
        }
        for (letter, map) in [('r', &maps.0), ('m', &maps.1), ('g', &maps.2)] {
            for (d, entries) in map {
                for (slot, steps) in entries {
                    texts
                        .entry(*d)
                        .or_default()
                        .push(format!("{letter}{slot}={}", self.steps_text(steps)));
                }
            }
        }
        texts
            .into_iter()
            .map(|(d, mut ts)| {
                ts.sort_unstable();
                (d, ts.join(" "))
            })
            .collect()
    }

    /// A place's steps as a header writes them: `|`-separated, a field by its offset and the
    /// name of the struct type it sits in, an open field by its number and its instance's
    /// name.  A name a token cannot hold ends the place there.
    pub(super) fn steps_text(&self, steps: &[PlaceStep]) -> String {
        let fits = |n: &str| !n.is_empty() && !n.contains([' ', '|', '=', ',']);
        let mut out: Vec<String> = Vec::new();
        for st in steps {
            out.push(match st {
                PlaceStep::Field { struct_tp, offset } if *struct_tp == u16::MAX => {
                    format!("F{offset}")
                }
                PlaceStep::Field { struct_tp, offset } => {
                    let n = &self.database.types[usize::from(*struct_tp)].name;
                    if !fits(n) {
                        out.push("D".to_string());
                        break;
                    }
                    format!("F{offset}.{n}")
                }
                PlaceStep::OpenField { open, f_nr } => {
                    let n = self.data.def(*open).name();
                    if !fits(n) {
                        out.push("D".to_string());
                        break;
                    }
                    format!("O{f_nr}.{n}")
                }
                PlaceStep::Element => "E".to_string(),
                PlaceStep::TupleMember(m) => format!("T{m}"),
                PlaceStep::Deeper => "D".to_string(),
            });
        }
        out.join("|")
    }

    /// [`Self::steps_text`] read back; a name this build does not know ends the place there.
    pub(super) fn steps_of(&self, text: &str) -> Vec<PlaceStep> {
        let mut out = Vec::new();
        for t in text.split('|').filter(|t| !t.is_empty()) {
            let (head, name) = t.split_once('.').unwrap_or((t, ""));
            let num = |h: &str| h.get(1..).and_then(|n| n.parse::<u16>().ok());
            let step = match head.as_bytes().first() {
                Some(b'F') if name.is_empty() => num(head).map(|offset| PlaceStep::Field {
                    struct_tp: u16::MAX,
                    offset,
                }),
                Some(b'F') => num(head).and_then(|offset| {
                    let tp = self.database.name(name);
                    (tp != u16::MAX).then_some(PlaceStep::Field {
                        struct_tp: tp,
                        offset,
                    })
                }),
                Some(b'O') => num(head).and_then(|f_nr| {
                    let open = self.data.def_nr(name);
                    (open != u32::MAX).then_some(PlaceStep::OpenField { open, f_nr })
                }),
                Some(b'E') => Some(PlaceStep::Element),
                Some(b'T') => num(head).map(PlaceStep::TupleMember),
                _ => None,
            };
            if let Some(st) = step {
                out.push(st);
            } else {
                out.push(PlaceStep::Deeper);
                break;
            }
        }
        out
    }

    /// `bound`: the depth the summaries keep — `None` for this compile's own walks, the
    /// deepest place one reads.
    #[expect(
        clippy::too_many_lines,
        reason = "single fixpoint build over reorder, move, and grow maps"
    )]
    fn build_vector_effect_maps(
        &self,
        op_ids: WalkOpIds,
        fn_values: &FnValueCalls,
        bound: Option<usize>,
    ) -> (EffectMap, EffectMap, EffectMap) {
        let mut reorder_map: EffectMap = HashMap::default();
        let mut move_map: EffectMap = HashMap::default();
        let mut grow_map: EffectMap = HashMap::default();
        let mut fn_links: HashMap<u32, HashMap<u16, ReplacePlace>> = HashMap::default();
        let mut fn_aliases: HashMap<u32, HashMap<u16, ReplacePlace>> = HashMap::default();
        let mut max_walk_steps: Option<usize> = None;

        for d_nr in 0..self.data.definitions() {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function) {
                continue;
            }
            let def_body = self.data.body(d_nr);
            if matches!(def_body.code.unspan(), Value::Null) {
                continue;
            }
            let links = collect_local_links(&def_body.code, &def_body.variables, self);
            let aliases = collect_local_source_aliases(&def_body.code, &def_body.variables, self);
            if !def_body.variables.done && !is_stdlib_sort_fn(&self.data, d_nr) {
                let mut named: Option<HashMap<u16, ReplacePlace>> = None;
                def_body.code.walk(&mut |n| {
                    if let Value::Loop(_) = n {
                        let mut has_walk = false;
                        n.any_node(&mut |inner| {
                            if let Value::Call(cd, cargs) = inner
                                && (*cd == op_ids.get_vn || *cd == op_ids.ref_vn)
                                && let Some(v) = cargs.first()
                            {
                                has_walk = true;
                                if let Some(raw) = self.replace_place_in(&def_body.variables, v) {
                                    let d1 = resolve_place_links(&raw, &links).steps.len();
                                    let named = named.get_or_insert_with(|| {
                                        collect_definition_places(
                                            &def_body.code,
                                            &def_body.variables,
                                            self,
                                        )
                                    });
                                    let d2 = resolve_full_place(&raw, &links, named).steps.len();
                                    let d = d1.max(d2);
                                    max_walk_steps = Some(max_walk_steps.map_or(d, |m| m.max(d)));
                                }
                                return false;
                            }
                            false
                        });
                        if has_walk && max_walk_steps.is_none() {
                            max_walk_steps = Some(0);
                        }
                    }
                });
            }
            if !links.is_empty() {
                fn_links.insert(d_nr, links);
            }
            if !aliases.is_empty() {
                fn_aliases.insert(d_nr, aliases);
            }
        }
        // A build that writes or reads headers cuts at the depth a header keeps: the deepest
        // place this build walks follows which files it parsed, and a cut that follows it
        // names a mover's type in the whole program and not in a file built alone (@PLN253).
        let own = max_walk_steps.map(|m| {
            if self.data.per_file {
                FACT_STEPS.max(m)
            } else {
                m
            }
        });
        let Some(max_steps) = bound.or(own) else {
            return (reorder_map, move_map, grow_map);
        };
        let empty_map = HashMap::default();

        // A callee placed from its header answers from the header what its body would have.
        for d_nr in 0..self.data.definitions() {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function)
                || !matches!(self.data.body(d_nr).code.unspan(), Value::Null)
            {
                continue;
            }
            let Some(Some(text)) =
                crate::scopes::placed_fact(&self.data, d_nr, crate::scopes::FACT_WALK_EFFECTS)
            else {
                continue;
            };
            for tok in text.split(' ') {
                let (head, steps) = tok.split_once('=').unwrap_or((tok, ""));
                let Some(slot) = head.get(1..).and_then(|n| n.parse::<u16>().ok()) else {
                    continue;
                };
                let steps = self.steps_of(steps);
                let map = match head.as_bytes().first() {
                    Some(b'r') => &mut reorder_map,
                    Some(b'm') => &mut move_map,
                    Some(b'g') => &mut grow_map,
                    _ => continue,
                };
                record_slot_effect(d_nr, slot, steps, max_steps, map);
            }
        }

        for d_nr in 0..self.data.definitions() {
            if !matches!(self.data.def(d_nr).def_type, DefType::Function) {
                continue;
            }
            let def_body = self.data.body(d_nr);
            if matches!(def_body.code.unspan(), Value::Null) {
                continue;
            }
            crate::data::checkpoint_def("parse/walk-effects", &self.data, d_nr);
            let links = fn_links.get(&d_nr).unwrap_or(&empty_map);
            let aliases = fn_aliases.get(&d_nr).unwrap_or(&empty_map);
            if is_stdlib_reorder_fn(&self.data, d_nr)
                && let Some(&self_var) = def_body.variables.arguments().first()
            {
                let pl = ReplacePlace {
                    root: self_var,
                    steps: Vec::new(),
                    binds_link: false,
                };
                record_param_or_capture_effect(
                    d_nr,
                    &pl,
                    &def_body.variables,
                    max_steps,
                    &mut reorder_map,
                );
                record_param_or_capture_effect(
                    d_nr,
                    &pl,
                    &def_body.variables,
                    max_steps,
                    &mut move_map,
                );
            }
            let (reorders, moves, grows) = self.collect_direct_node_effects(
                &def_body.variables,
                &def_body.code,
                links,
                aliases,
            );
            for p in reorders {
                record_param_or_capture_effect(
                    d_nr,
                    &p,
                    &def_body.variables,
                    max_steps,
                    &mut reorder_map,
                );
                record_param_or_capture_effect(
                    d_nr,
                    &p,
                    &def_body.variables,
                    max_steps,
                    &mut move_map,
                );
            }
            for p in moves {
                record_param_or_capture_effect(
                    d_nr,
                    &p,
                    &def_body.variables,
                    max_steps,
                    &mut move_map,
                );
            }
            for p in grows {
                record_param_or_capture_effect(
                    d_nr,
                    &p,
                    &def_body.variables,
                    max_steps,
                    &mut grow_map,
                );
            }
        }

        // Least fixpoint bounded by `max_steps`: `record_param_or_capture_effect` cuts a deeper
        // place there and ends it with `PlaceStep::Deeper`.
        let mut changed = !reorder_map.is_empty() || !move_map.is_empty() || !grow_map.is_empty();
        while changed {
            changed = false;
            for d_nr in 0..self.data.definitions() {
                if !matches!(self.data.def(d_nr).def_type, DefType::Function) {
                    continue;
                }
                let def_body = self.data.body(d_nr);
                if matches!(def_body.code.unspan(), Value::Null) {
                    continue;
                }
                crate::data::checkpoint_def("parse/walk-effects", &self.data, d_nr);
                let links = fn_links.get(&d_nr);
                let aliases = fn_aliases.get(&d_nr);
                let (cr, cm, cg) = self.collect_call_effects(
                    &def_body.variables,
                    d_nr,
                    &def_body.code,
                    &reorder_map,
                    &move_map,
                    &grow_map,
                    links,
                    aliases,
                    None,
                    fn_values,
                );
                for p in cr {
                    if record_param_or_capture_effect(
                        d_nr,
                        &p,
                        &def_body.variables,
                        max_steps,
                        &mut reorder_map,
                    ) {
                        changed = true;
                    }
                    if record_param_or_capture_effect(
                        d_nr,
                        &p,
                        &def_body.variables,
                        max_steps,
                        &mut move_map,
                    ) {
                        changed = true;
                    }
                }
                for p in cm {
                    if record_param_or_capture_effect(
                        d_nr,
                        &p,
                        &def_body.variables,
                        max_steps,
                        &mut move_map,
                    ) {
                        changed = true;
                    }
                }
                for p in cg {
                    if record_param_or_capture_effect(
                        d_nr,
                        &p,
                        &def_body.variables,
                        max_steps,
                        &mut grow_map,
                    ) {
                        changed = true;
                    }
                }
            }
        }
        (reorder_map, move_map, grow_map)
    }

    /// The places `subtree`'s own operators reorder, move and grow.
    fn collect_direct_node_effects(
        &self,
        vars: &Function,
        subtree: &Value,
        links: &HashMap<u16, ReplacePlace>,
        aliases: &HashMap<u16, ReplacePlace>,
    ) -> (Vec<ReplacePlace>, Vec<ReplacePlace>, Vec<ReplacePlace>) {
        let mut reorders = Vec::new();
        let mut moves = Vec::new();
        let mut grows = Vec::new();
        subtree.walk(&mut |node| {
            let Value::Call(d, args) = node else {
                return;
            };
            if is_stdlib_reorder_fn(&self.data, *d) {
                if let Some(arg0) = args.first()
                    && let Some(p) = self.resolve_vec_place(vars, arg0, links, aliases)
                {
                    push_unique(&mut reorders, p.clone());
                    push_unique(&mut moves, p);
                }
                return;
            }
            let name = self.data.def(*d).name();
            match name {
                "OpSortVector" | "OpReverseVector" => {
                    if let Some(arg0) = args.first()
                        && let Some(p) = self.resolve_vec_place(vars, arg0, links, aliases)
                    {
                        push_unique(&mut reorders, p.clone());
                        push_unique(&mut moves, p);
                    }
                }
                "OpInsertVector" | "OpRemoveVector" | "OpClearVector" | "OpClear"
                | "OpKeepRange" | "OpKeepVectorRange" | "OpPrependVector" | "OpHashRemove"
                | "OpClearKeyed" | "OpSetKeyed" => {
                    if let Some(arg0) = args.first()
                        && let Some(p) = self.resolve_vec_place(vars, arg0, links, aliases)
                    {
                        push_unique(&mut moves, p.clone());
                        push_unique(&mut grows, p);
                    }
                }
                "OpRemove" => {
                    if let Some(arg1) = args.get(1)
                        && let Some(p) = self.resolve_vec_place(vars, arg1, links, aliases)
                    {
                        push_unique(&mut moves, p.clone());
                        push_unique(&mut grows, p);
                    }
                }
                _ if name == "OpNewRecord"
                    || name == "OpNewRecordNP"
                    || name == "OpAppendVector"
                    || name == "OpAppendCopy"
                    || name == "OpPreAllocVector"
                    || name == "OpReserveVector"
                    || name == "OpAppendTextBytes"
                    || name.starts_with("OpPush") =>
                {
                    if let Some(p) = self.resolve_op_vec_place(vars, name, args, links, aliases) {
                        push_unique(&mut grows, p);
                    }
                }
                _ => {}
            }
        });
        (reorders, moves, grows)
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "interprocedural effect propagation across calls and closures"
    )]
    fn collect_call_effects(
        &self,
        vars: &Function,
        d_nr: u32,
        subtree: &Value,
        reorder_map: &EffectMap,
        move_map: &EffectMap,
        grow_map: &EffectMap,
        links: Option<&HashMap<u16, ReplacePlace>>,
        aliases: Option<&HashMap<u16, ReplacePlace>>,
        snapshot: Option<&FnWalkEnv<'_>>,
        fn_values: &FnValueCalls,
    ) -> (Vec<ReplacePlace>, Vec<ReplacePlace>, Vec<ReplacePlace>) {
        let def_body = self.data.body(d_nr);
        // A walk's own function is rewritten with its body taken out of the definition, so
        // the binds of its function values and the closure records it builds come from the
        // walk's snapshot (`FnWalkEnv`); read off the empty body, `g = flip; g(v)` reordered
        // nothing a walk over `v` could see, and a closure over `v` moved nothing of it.
        let (own_refs, own_builds);
        let (fnref_targets, clos_builds) = if let Some(env) = snapshot {
            (&env.fnref_targets, &env.clos_builds)
        } else {
            own_refs = collect_fnref_targets(&def_body.code);
            own_builds =
                collect_closure_builds(&def_body.code, &def_body.variables, &self.data, self);
            (&own_refs, &own_builds)
        };
        let empty = HashMap::default();
        let links_map = links.unwrap_or(&empty);
        let aliases_map = aliases.unwrap_or(&empty);
        let mut cr = Vec::new();
        let mut cm = Vec::new();
        let mut cg = Vec::new();

        subtree.walk(&mut |node| match node {
            Value::Call(callee, args) => {
                for (map, out) in [
                    (reorder_map, &mut cr),
                    (move_map, &mut cm),
                    (grow_map, &mut cg),
                ] {
                    self.map_callee_effects(
                        vars,
                        *callee,
                        args,
                        u16::MAX,
                        clos_builds,
                        links_map,
                        aliases_map,
                        map,
                        out,
                    );
                }
                // A function value handed to a slot the callee calls moves, here, what its
                // captures move: the closure records are this function's (`fn_value_calls`).
                // What it moves through its own parameters is what the callee hands it: where
                // the callee hands on a place of its own parameters, that argument's place here;
                // where it hands a value it reached otherwise, every other argument of this call.
                for k in fn_values.calls_param.get(callee).into_iter().flatten() {
                    let Some(a) = args.get(usize::from(*k)) else {
                        continue;
                    };
                    let FnArg::Targets(ts) = fn_arg(a, fnref_targets, &|_| None) else {
                        continue;
                    };
                    for (t, clos_var) in ts {
                        for (map, out) in [
                            (reorder_map, &mut cr),
                            (move_map, &mut cm),
                            (grow_map, &mut cg),
                        ] {
                            self.map_callee_effects(
                                vars,
                                t,
                                &[],
                                clos_var,
                                clos_builds,
                                links_map,
                                aliases_map,
                                map,
                                out,
                            );
                            for place in self.handed_param_effects(
                                *callee,
                                *k,
                                args,
                                map.get(&t).map_or(&[][..], Vec::as_slice),
                                fn_values,
                            ) {
                                push_unique(
                                    out,
                                    resolve_full_place(&place, links_map, aliases_map),
                                );
                            }
                        }
                    }
                }
            }
            Value::CallRef(fn_var, args) => {
                if let Some(targets) = fnref_targets.get(fn_var)
                    && !targets.is_empty()
                {
                    for &(target_d, clos_var) in targets {
                        for (map, out) in [
                            (reorder_map, &mut cr),
                            (move_map, &mut cm),
                            (grow_map, &mut cg),
                        ] {
                            self.map_callee_effects(
                                vars,
                                target_d,
                                args,
                                clos_var,
                                clos_builds,
                                links_map,
                                aliases_map,
                                map,
                                out,
                            );
                        }
                    }
                }
            }
            _ => {}
        });
        (cr, cm, cg)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "maps one callee's parameter and capture effects to caller places"
    )]
    fn map_callee_effects(
        &self,
        vars: &Function,
        callee: u32,
        args: &[Value],
        clos_var: u16,
        clos_builds: &HashMap<u16, HashMap<u16, ReplacePlace>>,
        links: &HashMap<u16, ReplacePlace>,
        aliases: &HashMap<u16, ReplacePlace>,
        effect_map: &EffectMap,
        out: &mut Vec<ReplacePlace>,
    ) {
        let Some(entries) = effect_map.get(&callee) else {
            return;
        };
        for (slot, steps) in entries {
            if slot & CAPTURE_SLOT_BIT != 0 {
                let off = slot & !CAPTURE_SLOT_BIT;
                if clos_var != u16::MAX
                    && let Some(cap_places) = clos_builds.get(&clos_var)
                    && let Some(cap_base) = cap_places.get(&off)
                {
                    let composed =
                        resolve_full_place(&cap_base.with_suffix_slice(steps), links, aliases);
                    push_unique(out, composed);
                }
            } else if let Some(arg) = args.get(*slot as usize)
                && let Some(base) = self.replace_place_in(vars, arg)
            {
                let composed = resolve_full_place(&base.with_suffix_slice(steps), links, aliases);
                push_unique(out, composed);
            }
        }
    }

    fn resolve_vec_place(
        &self,
        vars: &Function,
        expr: &Value,
        links: &HashMap<u16, ReplacePlace>,
        aliases: &HashMap<u16, ReplacePlace>,
    ) -> Option<ReplacePlace> {
        let raw = self.replace_place_in(vars, expr)?;
        Some(resolve_full_place(&raw, links, aliases))
    }

    fn resolve_op_vec_place(
        &self,
        vars: &Function,
        name: &str,
        args: &[Value],
        links: &HashMap<u16, ReplacePlace>,
        aliases: &HashMap<u16, ReplacePlace>,
    ) -> Option<ReplacePlace> {
        let mut p = self.resolve_vec_place(vars, args.first()?, links, aliases)?;
        if matches!(name, "OpNewRecord" | "OpNewRecordNP")
            && let Some(Value::Int(ptp)) = args.get(1).map(Value::unspan)
            && let Some(Value::Int(fld)) = args.get(2).map(Value::unspan)
            && let (Ok(ptp), Ok(fld)) = (u16::try_from(*ptp), u16::try_from(*fld))
            && fld != u16::MAX
        {
            let owner = self.database.key_owner(ptp);
            let offset = self.database.field_position(owner, fld);
            if offset != u16::MAX {
                p.steps.push(PlaceStep::Field {
                    struct_tp: owner,
                    offset,
                });
            }
        }
        Some(p)
    }

    fn rewrite_walks_in_value(
        &mut self,
        node: &mut Value,
        fn_scope: u16,
        cur_line: u32,
        env: &mut FnWalkEnv<'_>,
    ) {
        match node {
            Value::Span(bx) => {
                self.rewrite_walks_in_value(&mut bx.1, fn_scope, bx.0.line, env);
            }
            Value::Block(bl) | Value::Loop(bl) => {
                self.rewrite_walks_in_seq(&mut bl.operators, fn_scope, cur_line, env);
            }
            Value::Insert(ops) => {
                self.rewrite_walks_in_seq(ops, fn_scope, cur_line, env);
            }
            Value::If(c, t, e) => {
                self.rewrite_walks_in_value(c, fn_scope, cur_line, env);
                self.rewrite_walks_in_value(t, fn_scope, cur_line, env);
                self.rewrite_walks_in_value(e, fn_scope, cur_line, env);
            }
            Value::Return(v) | Value::Drop(v) | Value::Yield(v) => {
                self.rewrite_walks_in_value(v, fn_scope, cur_line, env);
            }
            Value::Set(_, rhs) | Value::TuplePut(_, _, rhs) => {
                self.rewrite_walks_in_value(rhs, fn_scope, cur_line, env);
            }
            Value::Call(_, args) | Value::CallRef(_, args) | Value::Tuple(args) => {
                for a in args {
                    self.rewrite_walks_in_value(a, fn_scope, cur_line, env);
                }
            }
            Value::Parallel(arms) => {
                for a in arms {
                    self.rewrite_walks_in_value(a, fn_scope, cur_line, env);
                }
            }
            _ => {}
        }
    }

    fn rewrite_walks_in_seq(
        &mut self,
        ops: &mut Vec<Value>,
        fn_scope: u16,
        mut cur_line: u32,
        env: &mut FnWalkEnv<'_>,
    ) {
        let mut i = 0;
        while i < ops.len() {
            if let Value::Line(n) = ops[i].unspan() {
                cur_line = *n;
                i += 1;
                continue;
            }
            // Recurse into inner statements / nested loops first (bottom-up).
            self.rewrite_walks_in_value(&mut ops[i], fn_scope, cur_line, env);
            self.own_keyed_removal_keep(&mut ops[i], fn_scope);

            let Some(kind) = self.classify_vec_walk_loop(&ops[i], &ops[..i], env) else {
                i += 1;
                continue;
            };
            let src_places = self.walk_source_places(&kind, env);

            // A8: check visible reorders inside the loop body (refusing any reorder not followed
            // directly on all paths by `break` of this loop or `return`).
            let mut has_terminal_reorder = false;
            let refused = self.check_visible_reorders_in_loop(
                &ops[i],
                &src_places,
                cur_line,
                env,
                &mut has_terminal_reorder,
            );
            if refused {
                i += 1;
                continue;
            }

            let iter_var = match &kind {
                VecWalkKind::Whole { iter_var, .. } | VecWalkKind::Slice { iter_var, .. } => {
                    *iter_var
                }
            };
            if let VecWalkKind::Whole { iter_var, .. } = &kind {
                self.own_removal_by_index(&mut ops[i], *iter_var);
            }
            // `@FR-I-Replace` — a walk whose view a marked replace rebinds to its own copy
            // (`walk switch`, `isolate_at_the_replace`): the replace is not a move of the vector
            // the walk follows, so its statements are parked while the walk's moves are read.
            // Any other move puts the walk on the table, whose slot the switch then moves onto
            // the copy: a plain fix-up beside a later move by name would shift the walk over
            // the copy.
            let view = match kind.parts().0.unspan() {
                Value::Var(v) => Some(*v),
                _ => None,
            };
            let mut parked = Vec::new();
            if let Some(v) = view {
                park_switched_writes(&mut ops[i], v, &mut parked);
            }
            let decline_reason = if parked.is_empty() {
                self.decline_or_plain_form(ops, &mut i, &kind, &src_places, env, fn_scope)
            } else {
                if let Value::Loop(lp) = ops[i].unspan_mut() {
                    super::walk_follow::spell_vector_clears(&mut lp.operators[1..], &self.data);
                }
                let mut grown = Vec::new();
                self.walk_decline_reason(&ops[i], &kind, &src_places, env, &mut grown)
            };
            let mut unpark = parked.into_iter();
            let Some(why) = decline_reason else {
                unpark_switched_writes(&mut ops[i], &mut unpark);
                if !env.is_default_file {
                    let _in_body =
                        crate::rewrite_census::InBody::enter("parse", env.def_name.as_str());
                    crate::rewrite_census::fired("R-WalkPlain", 1);
                }
                i += 1;
                continue;
            };

            if !env.is_default_file {
                // A site per walk: functions of one name in two files, and two loops of one
                // variable name, are each counted (`n_call:a` was one site for several walks).
                let at = format!(
                    "{}@{}#{}",
                    self.vars.name(iter_var),
                    env.decl_line,
                    env.next_site
                );
                crate::rewrite_census::declined_in("R-WalkPlain", env.def_name.as_str(), &at, why);
            }
            report_registered_walk(env, cur_line, self.vars.name(iter_var), why);

            let site = env.next_site;
            env.next_site = env.next_site.wrapping_add(1).max(1);
            let walk_var = self.vars.add_unique("walk", &env.walk_tp, fn_scope);
            self.vars.defined(walk_var);

            let begin_stmt = Self::build_walk_begin_stmt(walk_var, &kind, site, env);
            self.patch_registered_walk_loop(
                &mut ops[i],
                walk_var,
                &kind,
                fn_scope,
                has_terminal_reorder,
                &src_places,
                env,
            );
            unpark_switched_writes(&mut ops[i], &mut unpark);
            if let Some(v) = view
                && let Some(flag) = switch_flag(&ops[i], v)
            {
                let onto = self.data.def_nr("OpWalkOnto");
                switch_onto_the_copy(&mut ops[i], v, walk_var, env.op_ids.vec, onto);
                let eq = self.data.def_nr("OpEqInt");
                guard_index_fixups(&mut ops[i], iter_var, flag, eq);
            }
            let end_stmt = Value::Call(env.op_ids.end, vec![Value::Var(walk_var)]);

            ops.insert(i, begin_stmt);
            ops.insert(i + 2, end_stmt);
            i += 3;
        }
    }

    fn classify_vec_walk_loop(
        &self,
        stmt: &Value,
        preceding: &[Value],
        env: &FnWalkEnv<'_>,
    ) -> Option<VecWalkKind> {
        let Value::Loop(lp) = stmt.unspan() else {
            return None;
        };
        let first = lp.operators.first()?;
        if let Value::Set(lhs, _) = first.unspan()
            && self.vars.label(*lhs).starts_with("_slice_elm")
        {
            // Compiler-synthesised slice-to-vector copy (`materialize_iterator`), not a walk.
            return None;
        }
        // 1. Whole-vector walk (`Block("iter next", [Set(iter_var, step), ref_expr])`).
        let mut whole = None;
        first.any_node(&mut |n| {
            if let Value::Block(bl) = n
                && bl.name == "iter next"
                && bl.operators.len() >= 2
                && let Value::Set(iter_var, step_expr) = bl.operators[0].unspan()
            {
                let rev = step_expr
                    .any_node(&mut |s| matches!(s, Value::Block(rb) if rb.name == "rev step"))
                    || has_rev_init_for(*iter_var, preceding, env.op_ids.len_vec);
                if let Some(vec_expr) = find_vec_in_ref_expr(&bl.operators[1], env.op_ids) {
                    whole = Some(VecWalkKind::Whole {
                        vec_expr,
                        iter_var: *iter_var,
                        rev,
                    });
                    return true;
                }
            }
            false
        });
        if whole.is_some() {
            return whole;
        }

        // 2. Vector slice walk (`Block("Vector Index", [op_with_Iter_range])`).
        let mut slice = None;
        first.any_node(&mut |n| {
            if let Value::Block(bl) = n
                && bl.name == "Vector Index"
                && let Some(op) = bl.operators.first()
                && let Some(vec_expr) = find_vec_in_ref_expr(op, env.op_ids)
                && let Some((iter_var, rev)) = find_slice_iter_range(op, env.op_ids.lt_int)
                && let Some((lo_var, hi_var)) = self.find_slice_bounds_vars(preceding)
            {
                slice = Some(VecWalkKind::Slice {
                    vec_expr,
                    iter_var,
                    lo_var,
                    hi_var,
                    rev,
                });
                return true;
            }
            false
        });
        slice
    }

    fn find_slice_bounds_vars(&self, preceding: &[Value]) -> Option<(u16, u16)> {
        let mut lo_var = None;
        let mut hi_var = None;
        for s in preceding.iter().rev() {
            s.walk(&mut |n| {
                if let Value::Set(v, _) = n {
                    let nm = self.vars.label(*v);
                    if lo_var.is_none() && nm.starts_with("_slice_lo") {
                        lo_var = Some(*v);
                    } else if hi_var.is_none() && nm.starts_with("_slice_hi") {
                        hi_var = Some(*v);
                    }
                }
            });
            if lo_var.is_some() && hi_var.is_some() {
                return Some((lo_var?, hi_var?));
            }
        }
        Some((lo_var?, hi_var?))
    }

    fn walk_source_places(&self, kind: &VecWalkKind, env: &FnWalkEnv<'_>) -> Vec<ReplacePlace> {
        let vec_expr = match kind {
            VecWalkKind::Whole { vec_expr, .. } | VecWalkKind::Slice { vec_expr, .. } => vec_expr,
        };
        let mut out = Vec::new();
        if let Some(raw) = self.replace_place_of(vec_expr) {
            push_unique(&mut out, resolve_place_links(&raw, &env.links));
            let full = resolve_full_place(&raw, &env.links, &env.aliases);
            // `@FR-I-Position` — a view local the alias map cannot place (a choice, a `??`
            // default) is read where each value its one definition can give is: a move of
            // any of those places moves what the walk reads.
            if full.steps.is_empty()
                && !self.vars.is_argument(full.root)
                && !env.links.contains_key(&full.root)
                && !env.aliases.contains_key(&full.root)
                && let [def] = super::walk_holder::definitions(&env.code, full.root).as_slice()
            {
                let mut alts = Vec::new();
                self.alternative_places(def, &mut alts, 0);
                for p in alts {
                    push_unique(&mut out, resolve_place_links(&p, &env.links));
                    push_unique(&mut out, resolve_full_place(&p, &env.links, &env.aliases));
                }
            }
            push_unique(&mut out, full);
        }
        out
    }

    /// The places the value of `e` can be: each arm of a choice, the value and the default of a
    /// `??`, the operand of `x!`.  A literal or a null names no place.  A value of any other
    /// shape adds what `replace_place_of` reads, or nothing where it reads none — the reading
    /// the walk gave such a value before, a value of its own that no move reaches.
    fn alternative_places(&self, e: &Value, out: &mut Vec<ReplacePlace>, depth: u8) {
        if depth > 8 {
            return;
        }
        match e.unspan() {
            Value::Null => {}
            Value::If(_, a, b) => {
                self.alternative_places(a, out, depth + 1);
                self.alternative_places(b, out, depth + 1);
            }
            Value::Block(bl) if bl.name == "Vector" => {}
            Value::Block(bl)
                if bl.name == "ncc"
                    && let [Value::Set(t, x), last] = bl.operators.as_slice()
                    && let Value::If(_, a, dflt) = last.unspan()
                    && matches!(a.unspan(), Value::Var(v) if v == t) =>
            {
                self.alternative_places(x, out, depth + 1);
                self.alternative_places(dflt, out, depth + 1);
            }
            // A block's value is its last operator: an arm `{ vv[1] }`.
            Value::Block(bl) if bl.name != "ncr" && !bl.operators.is_empty() => {
                if let Some(last) = bl.operators.last() {
                    self.alternative_places(last, out, depth + 1);
                }
            }
            _ => {
                if let Some(p) = self.replace_place_of(e) {
                    push_unique(out, p);
                }
            }
        }
    }

    /// `@FR-I-Position` (`A8`) — check the loop body for any visible reorder (`sort`, `sort_by`,
    /// `reverse`) on `src_places` that is NOT immediately followed on all exit paths by `return`
    /// or `break` of this walked loop (`d >= loop_depth`).
    fn check_visible_reorders_in_loop(
        &self,
        loop_node: &Value,
        src_places: &[ReplacePlace],
        start_line: u32,
        env: &mut FnWalkEnv<'_>,
        has_terminal_reorder: &mut bool,
    ) -> bool {
        if src_places.is_empty() {
            return false;
        }
        let Value::Loop(lp) = loop_node.unspan() else {
            return false;
        };
        let mut refused = false;
        self.scan_seq_reorders(
            &lp.operators[1..],
            0,
            false,
            start_line,
            src_places,
            env,
            &mut refused,
            has_terminal_reorder,
        );
        refused
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "tracks loop depth, tail-exit reachability, and line numbers together"
    )]
    fn scan_seq_reorders(
        &self,
        stmts: &[Value],
        loop_depth: usize,
        tail_exits_walk: bool,
        mut cur_line: u32,
        src_places: &[ReplacePlace],
        env: &mut FnWalkEnv<'_>,
        refused: &mut bool,
        has_terminal_reorder: &mut bool,
    ) {
        for (idx, stmt) in stmts.iter().enumerate() {
            if let Value::Line(n) = stmt.unspan() {
                cur_line = *n;
                continue;
            }
            let rest_exits = suffix_exits_walk(&stmts[idx + 1..], loop_depth, tail_exits_walk);
            self.scan_node_reorders(
                stmt,
                loop_depth,
                rest_exits,
                cur_line,
                src_places,
                env,
                refused,
                has_terminal_reorder,
            );
        }
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "recursive companion to scan_seq_reorders"
    )]
    fn scan_node_reorders(
        &self,
        node: &Value,
        loop_depth: usize,
        exits_after: bool,
        cur_line: u32,
        src_places: &[ReplacePlace],
        env: &mut FnWalkEnv<'_>,
        refused: &mut bool,
        has_terminal_reorder: &mut bool,
    ) {
        match node {
            Value::Span(bx) => {
                self.scan_node_reorders(
                    &bx.1,
                    loop_depth,
                    exits_after,
                    bx.0.line,
                    src_places,
                    env,
                    refused,
                    has_terminal_reorder,
                );
            }
            Value::Block(bl) => {
                self.scan_seq_reorders(
                    &bl.operators,
                    loop_depth,
                    exits_after,
                    cur_line,
                    src_places,
                    env,
                    refused,
                    has_terminal_reorder,
                );
            }
            Value::Insert(ops) => {
                self.scan_seq_reorders(
                    ops,
                    loop_depth,
                    exits_after,
                    cur_line,
                    src_places,
                    env,
                    refused,
                    has_terminal_reorder,
                );
            }
            Value::Loop(bl) => {
                self.scan_seq_reorders(
                    &bl.operators,
                    loop_depth + 1,
                    false,
                    cur_line,
                    src_places,
                    env,
                    refused,
                    has_terminal_reorder,
                );
            }
            Value::If(c, t, e) => {
                self.scan_node_reorders(
                    c,
                    loop_depth,
                    false,
                    cur_line,
                    src_places,
                    env,
                    refused,
                    has_terminal_reorder,
                );
                self.scan_node_reorders(
                    t,
                    loop_depth,
                    exits_after,
                    cur_line,
                    src_places,
                    env,
                    refused,
                    has_terminal_reorder,
                );
                self.scan_node_reorders(
                    e,
                    loop_depth,
                    exits_after,
                    cur_line,
                    src_places,
                    env,
                    refused,
                    has_terminal_reorder,
                );
            }
            _ => {
                let reordered = self.stmt_reordered_places(node, env);
                for rp in reordered {
                    if places_match_same_vec(&rp, src_places, &self.database)
                        || self.shares_a_param_store(env.d_nr, &rp, src_places)
                    {
                        if exits_after {
                            *has_terminal_reorder = true;
                        } else if places_match_same_vec(&rp, src_places, &self.database)
                            || self.shares_an_argument_store(env.d_nr, &rp, src_places)
                        {
                            *refused = true;
                            let vname = display_vec_name(&self.vars, rp.root);
                            env.diagnostics.push((
                                env.file,
                                cur_line,
                                format!(
                                    "cannot reorder `{vname}` (sort, sort_by or reverse) while \
                                     walking it — reorder it after the loop, or `break` / `return` \
                                     right after reordering"
                                ),
                            ));
                        }
                    }
                }
            }
        }
    }

    fn stmt_reordered_places(&self, stmt: &Value, env: &FnWalkEnv<'_>) -> Vec<ReplacePlace> {
        let (mut reorders, _, _) =
            self.collect_direct_node_effects(&self.vars, stmt, &env.links, &env.aliases);
        let (cr, _, _) = self.collect_call_effects(
            &self.vars,
            env.d_nr,
            stmt,
            env.reorder_map,
            env.move_map,
            env.grow_map,
            Some(&env.links),
            Some(&env.aliases),
            Some(env),
            env.fn_values,
        );
        for p in cr {
            push_unique(&mut reorders, p);
        }
        reorders
    }

    /// Decide whether `R-WalkPlain` admits this walk (`None`) or declines it (`Some(reason)`).
    /// `@FR-F-ParamHeap` × `@FR-I-Write` — does a write at `p` reach a walk over `src_places`
    /// through a parameter store they share?  Two heap parameters may name one store
    /// (`g(buf, buf)`, `g(h.items, h)`; [`crate::data::store_sharing_params`]), and where in the
    /// other the shared store sits is not known, so a write rooted at one reaches a walk rooted
    /// at the other whatever the steps — the safe direction.  [`ReplacePlace::replaces`] is
    /// left alone: the replacement analysis reads it, and rebinding a parameter's NAME writes
    /// nothing a sibling reaches.
    ///
    /// `@FR-L-CapHeap` — a record a lambda captured is the caller's as an argument is, so each
    /// capture counts as one more parameter ([`Self::shares_a_captured_store`]).
    fn shares_a_param_store(
        &self,
        d_nr: u32,
        p: &ReplacePlace,
        src_places: &[ReplacePlace],
    ) -> bool {
        self.shares_an_argument_store(d_nr, p, src_places)
            || src_places
                .iter()
                .any(|sp| self.shares_a_captured_store(d_nr, p, sp))
    }

    fn shares_an_argument_store(
        &self,
        d_nr: u32,
        p: &ReplacePlace,
        src_places: &[ReplacePlace],
    ) -> bool {
        let others = crate::data::store_sharing_params(&self.data, d_nr, p.root);
        !others.is_empty() && src_places.iter().any(|sp| others.contains(&sp.root))
    }

    /// May `a` and `b`, one of them at least in a lambda's capture, name one store: two
    /// captures, or a capture and an argument, whose types overlap?  Two places of the SAME
    /// capture are compared by their steps.
    fn shares_a_captured_store(&self, d_nr: u32, a: &ReplacePlace, b: &ReplacePlace) -> bool {
        let captured = |p: &ReplacePlace| self.vars.label(p.root) == "__closure";
        if !captured(a) && !captured(b) || a.root == b.root && a.steps.first() == b.steps.first() {
            return false;
        }
        // What the program calls the value: a capture by its slot, an argument by itself.  A
        // buffer the compiler adds is neither (`@FR-F-Ret`).
        let named = |p: &ReplacePlace| -> Option<Vec<Type>> {
            if captured(p) {
                return Some(vec![self.captured_at(p).unwrap_or(Type::Unknown(0))]);
            }
            let given = self.vars.is_argument(p.root)
                && !self
                    .data
                    .def(d_nr)
                    .attributes()
                    .iter()
                    .any(|at| at.hidden && at.name == self.vars.name(p.root));
            given.then(|| vec![self.vars.tp(p.root).clone()])
        };
        let (Some(ta), Some(tb)) = (named(a), named(b)) else {
            return false;
        };
        let holds = |x: &Type, y: &Type| {
            crate::data::type_may_hold(
                &self.data,
                x.peel_link(),
                std::slice::from_ref(y.peel_link()),
            )
        };
        ta.iter()
            .any(|x| tb.iter().any(|y| holds(x, y) || holds(y, x)))
    }

    /// The type of the capture the place `p` of a closure record reads.
    fn captured_at(&self, p: &ReplacePlace) -> Option<Type> {
        let Type::Reference(rec, _) = self.vars.tp(p.root).base() else {
            return None;
        };
        let Some(PlaceStep::Field { offset, .. }) = p.steps.first() else {
            return None;
        };
        let known = usize::from(self.data.def(*rec).known_type());
        let Parts::Struct(fields) = &self.database.types.get(known)?.parts else {
            return None;
        };
        let name = &fields.iter().find(|f| f.position == *offset)?.name;
        let at = self.data.attr(*rec, name);
        (at != usize::MAX).then(|| crate::data::capture_type(&self.data, *rec, at))
    }

    /// `@FR-N-Store` — is the place `node` reads declared with a type that holds no null, whatever
    /// its index answers?  (An element with a tag is read as the field at 0 of its slot, so the
    /// slot is asked as well: that of an `E?` holds the null.)
    pub(crate) fn place_is_dense(&self, node: &Value) -> bool {
        let Some(mut p) = self.replace_place_of(node) else {
            return false;
        };
        let holds_none = |p: &ReplacePlace| {
            self.place_types(p)
                .is_some_and(|ts| !ts.is_empty() && !ts.iter().any(Type::is_optional))
        };
        holds_none(&p)
            && (!matches!(p.steps.pop(), Some(PlaceStep::Field { .. })) || holds_none(&p))
    }

    /// The declared types the place `p` may have, read off its root variable and its steps:
    /// more than one where a field is read from a struct-enum value whose variant the place
    /// does not name — every variant with a field at that offset counts.  `None` where a step
    /// leaves what the declarations say (a keyed lookup, an unknown layout), which every
    /// caller reads as "cannot tell".
    fn place_types(&self, p: &ReplacePlace) -> Option<Vec<Type>> {
        self.place_types_in(&self.vars, p)
    }

    /// [`Self::place_types`] for a place of the function whose variables are `vars`.
    fn place_types_in(&self, vars: &Function, p: &ReplacePlace) -> Option<Vec<Type>> {
        let mut now = vec![vars.tp(p.root).clone()];
        for step in &p.steps {
            let mut next = Vec::new();
            for t in now {
                match (step, t.peel_link().clone()) {
                    (PlaceStep::Element, Type::Vector(e, _)) => next.push(*e),
                    (PlaceStep::TupleMember(i), Type::Tuple(ms)) => {
                        next.push(ms.get(usize::from(*i))?.clone());
                    }
                    (
                        PlaceStep::Field { struct_tp, offset },
                        Type::Reference(d, _) | Type::Enum(d, true, _),
                    ) => {
                        // A step that names the value's own type, or none, names no variant.
                        let any_variant =
                            *struct_tp == u16::MAX || self.data.def(d).known_type() == *struct_tp;
                        let variants: Vec<u32> = self.data.children_of(d).collect();
                        for owner in std::iter::once(d).chain(variants.iter().copied()) {
                            let known = self.data.def(owner).known_type();
                            if !any_variant && known != *struct_tp {
                                continue;
                            }
                            let fields = match self
                                .database
                                .types
                                .get(usize::from(known))
                                .map(|k| &k.parts)
                            {
                                Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) => fields,
                                // The enum itself holds no field, and neither does a variant
                                // without a record.
                                _ if owner != d || !variants.is_empty() => continue,
                                _ => return None,
                            };
                            // A record with no field at this position is not the place's type.
                            let Some(field) = fields.iter().find(|f| f.position == *offset) else {
                                continue;
                            };
                            let a = self.data.attr(owner, &field.name);
                            if a >= self.data.attributes(owner) {
                                return None;
                            }
                            next.push(self.data.attr_type(owner, a));
                        }
                    }
                    // A scalar, a record or an enum value has no element: the place reads
                    // another variant's field, so this candidate is not its type.
                    (
                        PlaceStep::Element,
                        Type::Integer(_)
                        | Type::Boolean
                        | Type::Float
                        | Type::Single
                        | Type::Character
                        | Type::Text(_)
                        | Type::Reference(_, _)
                        | Type::Enum(_, _, _),
                    ) => {}
                    _ => return None,
                }
            }
            if next.is_empty() {
                return None;
            }
            now = next;
        }
        Some(now)
    }

    /// Why a walk whose only movers sit under another parameter (`movers`) is registered:
    /// `move_param_apart_by_type` where the declared types of the places rule every mover
    /// out, else what holds it (`@FR-R-WalkPlain`).
    fn param_move_reason(
        &self,
        env: &FnWalkEnv<'_>,
        src_places: &[ReplacePlace],
        movers: &[&ReplacePlace],
    ) -> &'static str {
        let flat = |ts: Option<Vec<Vec<Type>>>| ts.map(|v| v.concat());
        // Of a place's candidate types the walk reads a vector and a move changes a
        // collection: a candidate that is neither is another variant's field.
        let peel = |t: &Type| t.peel_link().clone();
        let only = |ts: Option<Vec<Type>>, keep: fn(&Type) -> bool| {
            let kept: Vec<Type> = ts?.iter().map(peel).filter(keep).collect();
            (!kept.is_empty()).then_some(kept)
        };
        // The source places are names of the ONE walked vector (`walk_source_places`):
        // its type is a candidate of each, so of all.  Names that agree on no type
        // keep every candidate.
        let named: Option<Vec<Vec<Type>>> = src_places
            .iter()
            .map(|sp| {
                only(self.place_types(sp), |t| {
                    matches!(t.base(), Type::Vector(_, _))
                })
            })
            .collect();
        let walked = named.map(|named| {
            let common: Vec<Type> = named.first().map_or_else(Vec::new, |first| {
                first
                    .iter()
                    .filter(|t| named.iter().all(|n| n.iter().any(|o| o.is_equal(t))))
                    .cloned()
                    .collect()
            });
            if common.is_empty() {
                named.concat()
            } else {
                common
            }
        });
        let moved = only(
            flat(movers.iter().map(|mp| self.place_types(mp)).collect()),
            |t| {
                !matches!(
                    t.base(),
                    Type::Integer(_)
                        | Type::Boolean
                        | Type::Float
                        | Type::Single
                        | Type::Character
                        | Type::Text(_)
                )
            },
        );
        // @PLN241 P1a — does some call fail to show a mover's parameter apart from a walked
        // one?  Asked of the calls alone: it needs no type.
        // A capture is no argument, so no call shows it apart.
        let seen_shared = movers.iter().any(|mp| {
            src_places
                .iter()
                .any(|sp| self.shares_a_captured_store(env.d_nr, mp, sp))
                || crate::data::store_sharing_params(&self.data, env.d_nr, mp.root)
                    .iter()
                    .filter(|o| src_places.iter().any(|sp| sp.root == **o))
                    .any(|o| {
                        let key = (env.d_nr, mp.root.min(*o), mp.root.max(*o));
                        env.shared_at_calls.contains_key(&key)
                    })
        });
        if let Ok(f) = std::env::var("LOFT_TRACE_WALK_MOVE")
            && env.def_name.contains(&f)
        {
            let show = |p: &ReplacePlace| {
                format!(
                    "{}:{}={:?}",
                    self.vars.name(p.root),
                    self.steps_text(&p.steps),
                    self.place_types(p).map(|ts| ts
                        .iter()
                        .map(|t| t.source_name(&self.data))
                        .collect::<Vec<_>>())
                )
            };
            eprintln!(
                "[walk-move] {} src=[{}] movers=[{}] walked={} moved={} seen_shared={seen_shared}",
                env.def_name,
                src_places.iter().map(show).collect::<Vec<_>>().join("; "),
                movers
                    .iter()
                    .map(|m| show(m))
                    .collect::<Vec<_>>()
                    .join("; "),
                walked.is_some(),
                moved.is_some()
            );
        }
        match (walked, moved) {
            (Some(walked), Some(moved))
                if !moved
                    .iter()
                    .any(|m| crate::data::type_may_hold(&self.data, m, &walked)) =>
            {
                "move_param_apart_by_type"
            }
            _ if !seen_shared => "move_param_apart_at_calls",
            (Some(_), Some(_)) => "move_param",
            _ => "move_param_type_unknown",
        }
    }

    /// Why the moves a walk's body makes or calls register it, or `None` where none does.
    fn move_reason(
        &self,
        env: &FnWalkEnv<'_>,
        src_places: &[ReplacePlace],
        direct_moves: &[ReplacePlace],
        call_moves: &[ReplacePlace],
    ) -> Option<&'static str> {
        // @PLN241 P0 — the reason names WHERE the movers sit: `param` a move that reaches the
        // walk only because two parameters may share a store, `callee` a move a callee makes,
        // `body` a move the body itself makes.  Which walk is registered is unchanged.
        let reaches = |mp: &ReplacePlace| mp_affects_walk(mp, src_places, &self.database);
        let shared = |mp: &ReplacePlace| self.shares_a_param_store(env.d_nr, mp, src_places);
        let by_param = direct_moves
            .iter()
            .chain(call_moves.iter())
            .any(|mp| !reaches(mp) && shared(mp));
        let by_callee = call_moves.iter().any(reaches);
        let by_body = direct_moves.iter().any(reaches);
        match (by_param, by_callee, by_body) {
            (false, false, false) => None,
            (false, false, true) => Some("move_body"),
            (false, true, false) => Some("move_callee"),
            (false, true, true) => Some("move_body_callee"),
            (true, false, false) => {
                // @PLN241 P1, report only — a move reaches a walk only on the walked vector
                // or on one whose elements hold it; the declared types of the two places
                // rule that out wherever they sit.
                let movers: Vec<&ReplacePlace> = direct_moves
                    .iter()
                    .chain(call_moves.iter())
                    .filter(|mp| !reaches(mp) && shared(mp))
                    .collect();
                let why = self.param_move_reason(env, src_places, &movers);
                // `@FR-R-WalkPlain` — a move that is apart by type reaches no walk: the step
                // stays plain.
                // `LOFT_NO_WALK_APART=1` registers such a walk as before.
                // @PLN241 P1a — and so does one whose two parameters every call shows apart
                // (`param_pairs_shared_at_calls`): no call hands them one store, so the
                // mover's store is never the walked one.  `LOFT_NO_WALK_APART_CALLS=1`
                // registers it as before.
                let off = match why {
                    "move_param_apart_by_type" => {
                        crate::env_once!(
                            std::env::var("LOFT_NO_WALK_APART").is_ok_and(|v| v != "0")
                        )
                    }
                    "move_param_apart_at_calls" => crate::env_once!(
                        std::env::var("LOFT_NO_WALK_APART_CALLS").is_ok_and(|v| v != "0")
                    ),
                    _ => true,
                };
                off.then_some(why)
            }
            (true, false, true) => Some("move_param_body"),
            (true, true, false) => Some("move_param_callee"),
            (true, true, true) => Some("move_param_body_callee"),
        }
    }

    /// Why the walk at `ops[*i]` keeps the table, or `None` when its plain step stays: no move
    /// reaches it, or one of the forms below follows what does.  A form that answers `false`
    /// leaves the loop untouched, so the reason it had registers the walk as before.  When the
    /// form puts statements before the loop, `*i` moves past them.
    fn decline_or_plain_form(
        &mut self,
        ops: &mut Vec<Value>,
        i: &mut usize,
        kind: &VecWalkKind,
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
        fn_scope: u16,
    ) -> Option<&'static str> {
        let mut grown = Vec::new();
        if let Value::Loop(lp) = ops[*i].unspan_mut() {
            super::walk_follow::spell_vector_clears(&mut lp.operators[1..], &self.data);
        }
        let decline_reason = self.walk_decline_reason(&ops[*i], kind, src_places, env, &mut grown);
        let (decline_reason, masked) =
            self.callee_moves_masked(&ops[*i], kind, decline_reason, src_places, env);
        // @PLN241 P1c — a walk that only a holder's growth reaches re-reads its vector
        // from a root the growth does not move, and keeps its plain step
        // (`walk_holder.rs`, `LOFT_NO_WALK_HOLDER=1` registers it as before).
        let holder_form = decline_reason == Some("holder") && {
            let vec_expr = match kind {
                VecWalkKind::Whole { vec_expr, .. } | VecWalkKind::Slice { vec_expr, .. } => {
                    vec_expr.clone()
                }
            };
            let scope = HolderScope {
                code: &env.code,
                links: &env.links,
                aliases: &env.aliases,
                grown: &grown,
            };
            self.reread_holder_views(&mut ops[*i], &vec_expr, &scope)
        };
        // @PLN241 P1b step b — a walk whose every move is an insert or a removal its body
        // makes by a name of the walked vector follows them beside each move, without the
        // table (`walk_follow.rs`, `LOFT_NO_WALK_FIXUP=1` registers it as before).
        let mut body_form = false;
        let (vec_expr, iter_var, rev, slice) = kind.parts();
        if !holder_form
            && decline_reason == Some("move_body")
            && let Some(names) = self.followable_body_moves(
                masked.as_ref().unwrap_or(&ops[*i]),
                *iter_var,
                vec_expr,
                slice.map(|s| (s, *rev)),
                src_places,
                env,
            )
            && (grown.is_empty() || {
                let scope = HolderScope {
                    code: &env.code,
                    links: &env.links,
                    aliases: &env.aliases,
                    grown: &grown,
                };
                self.reread_holder_views(&mut ops[*i], vec_expr, &scope)
            })
            && let Some(init) = self.follow_moves_in_a_plain_walk(
                &mut ops[*i],
                *iter_var,
                vec_expr,
                &names,
                *rev,
                slice,
                fn_scope,
            )
        {
            for stmt in init {
                ops.insert(*i, stmt);
                *i += 1;
            }
            body_form = true;
        }
        // @PLN241 step 3 — a walk whose every move is an insert or a removal its body makes
        // on the holder its vector is read from reads that vector at a holder index the
        // moves keep (`walk_holder.rs`, `LOFT_NO_WALK_HOLDER_MOVES=1` registers it as before).
        let mut holder_moves_form = false;
        if !holder_form
            && !body_form
            && decline_reason == Some("move_body")
            && let VecWalkKind::Whole {
                vec_expr, iter_var, ..
            } = kind
            && let Some((h, hp)) = self.holder_moves_only(&ops[*i], *iter_var, src_places, env)
        {
            let mut held = grown.clone();
            push_unique(&mut held, hp);
            let scope = HolderScope {
                code: &env.code,
                links: &env.links,
                aliases: &env.aliases,
                grown: &held,
            };
            if let Some(init) =
                self.follow_holder_moves(&mut ops[*i], vec_expr, &scope, h, *iter_var, fn_scope)
            {
                for stmt in init {
                    ops.insert(*i, stmt);
                    *i += 1;
                }
                holder_moves_form = true;
            }
        }
        if holder_form || body_form || holder_moves_form {
            None
        } else {
            decline_reason
        }
    }

    /// @PLN241 step 3 — the holder a walk's every move is made on, with its place: each insert
    /// or removal that reaches the walk names one variable `h` whose place lies strictly
    /// above the walked vector, each insert is the right side of an assignment (the form the
    /// fix-up rewrites), and nothing else moves or reorders what the walk reads.  `None` when
    /// any move is of another shape — a move of the walked vector itself, through a callee, a
    /// `#remove` of another walk, a `clear` — or the walk has no `iter next` header; those
    /// keep the table, which follows any move.
    fn holder_moves_only(
        &self,
        loop_node: &Value,
        iter_var: u16,
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
    ) -> Option<(u16, ReplacePlace)> {
        let Value::Loop(lp) = loop_node.unspan() else {
            return None;
        };
        if !lp.operators[0].any_node(&mut |n| matches!(n, Value::Block(b) if b.name == "iter next"))
        {
            return None;
        }
        let body = &lp.operators[1..];
        if body
            .iter()
            .any(|s| s.any_node(&mut |n| is_whole_walk_last_expr(n, iter_var, env.op_ids)))
        {
            return None;
        }
        let insert = self.data.def_nr("OpInsertVector");
        let remove = self.data.def_nr("OpRemoveVector");
        let reaches = |arg: Option<&Value>| {
            arg.and_then(|a| self.resolve_vec_place(&self.vars, a, &env.links, &env.aliases))
                .is_none_or(|p| mp_affects_walk(&p, src_places, &self.database))
        };
        let mut ok = true;
        let mut holders: Vec<u16> = Vec::new();
        let mut inserts = 0usize;
        let mut set_inserts = 0usize;
        for stmt in body {
            stmt.walk(&mut |n| match n {
                Value::Set(_, rhs) => {
                    if let Value::Call(d, args) = rhs.unspan()
                        && *d == insert
                        && reaches(args.first())
                    {
                        set_inserts += 1;
                    }
                }
                Value::Call(d, args) => {
                    let name = self.data.def(*d).name();
                    if *d == env.op_ids.op_remove {
                        let own = matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == iter_var);
                        if !own && reaches(args.get(1)) {
                            ok = false;
                        }
                    } else if *d == insert || *d == remove {
                        if reaches(args.first()) {
                            match args.first().map(Value::unspan) {
                                Some(Value::Var(h)) => push_unique(&mut holders, *h),
                                _ => ok = false,
                            }
                            if *d == insert {
                                inserts += 1;
                            }
                        }
                    } else if matches!(
                        name,
                        "OpClearVector"
                            | "OpClear"
                            | "OpKeepRange"
                            | "OpKeepVectorRange"
                            | "OpPrependVector"
                            | "OpHashRemove"
                            | "OpClearKeyed"
                            | "OpSetKeyed"
                            | "OpSortVector"
                            | "OpReverseVector"
                    ) && reaches(args.first())
                    {
                        ok = false;
                    }
                }
                _ => {}
            });
        }
        let [h] = holders.as_slice() else {
            return None;
        };
        if !ok || inserts != set_inserts {
            return None;
        }
        let hp = self.resolve_vec_place(&self.vars, &Value::Var(*h), &env.links, &env.aliases)?;
        is_strict_holder_prefix(&hp, src_places, &self.database).then_some((*h, hp))
    }

    /// The reason a walk's body keeps it on the table whatever it moves: a `yield` (its frame
    /// is suspended while the caller moves the vector), a function value no map says the
    /// moves of, or a cursor's removal.  `None` lets the moves decide.
    fn unfollowed_in_body(
        body_stmts: &[Value],
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
    ) -> Option<&'static str> {
        let mut has_yield = false;
        let mut has_opaque_callref = false;
        let mut has_cursor_remove = false;
        for s in body_stmts {
            s.walk(&mut |n| match n {
                Value::Yield(_) => has_yield = true,
                Value::Call(d, _) if *d == env.op_ids.cursor_rem => has_cursor_remove = true,
                // A callee that may call a function value nothing resolves moves what that
                // value moves, which no map says (`opaque_callers`).
                Value::Call(d, _) if env.opaque_callers.contains(d) => has_opaque_callref = true,
                Value::Call(d, args) if Self::hands_an_unseen_function(*d, args, env) => {
                    has_opaque_callref = true;
                }
                Value::CallRef(fn_var, args) => {
                    let targets = env.fnref_targets.get(fn_var);
                    let resolved = targets.is_some_and(|t| !t.is_empty());
                    if !resolved && Self::callref_can_reach_source(*fn_var, args, src_places, env) {
                        has_opaque_callref = true;
                    }
                    if targets
                        .is_some_and(|t| t.iter().any(|(d, _)| env.opaque_callers.contains(d)))
                    {
                        has_opaque_callref = true;
                    }
                }
                _ => {}
            });
        }
        if has_yield {
            return Some("yield");
        }
        if has_opaque_callref {
            return Some("call_ref");
        }
        has_cursor_remove.then_some("move_cursor")
    }

    fn walk_decline_reason(
        &self,
        loop_node: &Value,
        kind: &VecWalkKind,
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
        grown: &mut Vec<ReplacePlace>,
    ) -> Option<&'static str> {
        if crate::env_once!(std::env::var("LOFT_NO_WALK_PLAIN").is_ok_and(|v| v != "0")) {
            return Some("switch");
        }
        let Value::Loop(lp) = loop_node.unspan() else {
            return None;
        };
        let body_stmts = &lp.operators[1..];
        if let Some(why) = Self::unfollowed_in_body(body_stmts, src_places, env) {
            return Some(why);
        }
        if src_places.is_empty() {
            return None;
        }

        let iter_var = match kind {
            VecWalkKind::Whole { iter_var, .. } | VecWalkKind::Slice { iter_var, .. } => *iter_var,
        };
        let is_slice = matches!(kind, VecWalkKind::Slice { .. });
        // `@FR-I-Remove` — the plain step answers a walk's own removal by stepping the index
        // back, which a second removal in one pass would read as the element before: one that
        // can run twice is a move the plain walk follows (`walk_follow.rs`), which knows the
        // element is gone and removes nothing then.
        let has_whole_last = !is_slice
            && (body_stmts
                .iter()
                .any(|s| s.any_node(&mut |n| is_whole_walk_last_expr(n, iter_var, env.op_ids)))
                || super::walk_follow::own_removal_may_repeat(
                    body_stmts,
                    iter_var,
                    env.op_ids.op_remove,
                ));

        // @PLN241 P1b — what a statement after which every path leaves the walk moves, the walk
        // never steps over: its effects are read off the body without those statements.
        let stepped_body = body_without_exits(body_stmts);
        let body_stmts: &[Value] = stepped_body.as_deref().unwrap_or(body_stmts);
        let mut direct_reorders = Vec::new();
        let mut direct_moves = Vec::new();
        let mut direct_grows = Vec::new();
        for s in body_stmts {
            self.collect_direct_node_effects_filtered(
                s,
                iter_var,
                is_slice,
                has_whole_last,
                env,
                &mut direct_reorders,
                &mut direct_moves,
                &mut direct_grows,
            );
        }
        let mut call_moves = Vec::new();
        let mut call_grows = Vec::new();
        for s in body_stmts {
            let (_, cm, cg) = self.collect_call_effects(
                &self.vars,
                env.d_nr,
                s,
                env.reorder_map,
                env.move_map,
                env.grow_map,
                Some(&env.links),
                Some(&env.aliases),
                Some(env),
                env.fn_values,
            );
            for p in cm {
                push_unique(&mut call_moves, p);
            }
            for p in cg {
                push_unique(&mut call_grows, p);
            }
        }

        // The holders that grow are named even where a move registers the walk: a walk that
        // follows its moves without the table re-reads its vector past them as well.
        for gp in direct_grows.iter().chain(call_grows.iter()) {
            if is_strict_holder_prefix(gp, src_places, &self.database) {
                push_unique(grown, gp.clone());
            }
        }
        // `@FR-I-Position` — a reorder of what MAY be the walked vector under a capture's name:
        // the walk is registered, so the reorder halts where it is that vector and only there.
        if body_stmts.iter().any(|s| {
            self.stmt_reordered_places(s, env).iter().any(|rp| {
                src_places
                    .iter()
                    .any(|sp| self.shares_a_captured_store(env.d_nr, rp, sp))
            })
        }) {
            return Some("reorder_capture");
        }
        if let Some(why) = self.move_reason(env, src_places, &direct_moves, &call_moves) {
            return Some(why);
        }
        if !grown.is_empty() {
            return Some("holder");
        }
        // `@FR-R-WalkPlain` — an append to the walked vector itself keeps the walk from the plain
        // form: the plain step reads the length once, and `(I-Position)` gives an element
        // appended ahead in its turn.  The body cannot name the vector to append (the mutation
        // guard refuses it), but a link bound before the loop, or a link to its holder, can
        // (P13-D1).
        if !crate::env_once!(std::env::var_os("LOFT_NO_WALK_GROW_DECLINE").is_some())
            && direct_grows
                .iter()
                .chain(call_grows.iter())
                .any(|gp| mp_affects_walk(gp, src_places, &self.database))
        {
            return Some("grow");
        }

        None
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "filters direct body effects for own-walk #remove and terminal reorders"
    )]
    fn collect_direct_node_effects_filtered(
        &self,
        stmt: &Value,
        own_iter_var: u16,
        is_slice: bool,
        stmt_has_whole_last: bool,
        env: &FnWalkEnv<'_>,
        reorders: &mut Vec<ReplacePlace>,
        moves: &mut Vec<ReplacePlace>,
        grows: &mut Vec<ReplacePlace>,
    ) {
        stmt.walk(&mut |node| {
            let Value::Call(d, args) = node else {
                return;
            };
            let name = self.data.def(*d).name();
            if *d == env.op_ids.op_remove {
                let is_own_whole_remove = !is_slice
                    && !stmt_has_whole_last
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == own_iter_var);
                if !is_own_whole_remove
                    && let Some(arg1) = args.get(1)
                    && let Some(p) = self.resolve_vec_place(&self.vars, arg1, &env.links, &env.aliases)
                {
                    push_unique(moves, p.clone());
                    push_unique(grows, p);
                }
                return;
            }
            if matches!(name, "OpSortVector" | "OpReverseVector")
                || is_stdlib_reorder_fn(&self.data, *d)
            {
                let _ = reorders;
                return;
            }
            match name {
                "OpInsertVector"
                | "OpRemoveVector"
                | "OpClearVector"
                | "OpClear"
                | "OpKeepRange"
                | "OpKeepVectorRange"
                | "OpPrependVector"
                | "OpHashRemove"
                | "OpClearKeyed"
                | "OpSetKeyed" => {
                    if let Some(arg0) = args.first()
                        && let Some(p) = self.resolve_vec_place(&self.vars, arg0, &env.links, &env.aliases)
                    {
                        push_unique(moves, p.clone());
                        push_unique(grows, p);
                    }
                }
                _ if name == "OpNewRecord"
                    || name == "OpNewRecordNP"
                    || name == "OpAppendVector"
                    || name == "OpAppendCopy"
                    || name == "OpPreAllocVector"
                    || name == "OpReserveVector"
                    || name == "OpAppendTextBytes"
                    || name.starts_with("OpPush") =>
                {
                    if let Some(p) =
                        self.resolve_op_vec_place(&self.vars, name, args, &env.links, &env.aliases)
                    {
                        push_unique(grows, p);
                    }
                }
                _ => {}
            }
        });
    }

    /// A call that hands a function value to a slot its callee calls, where that value is one
    /// whose moves no map holds (`opaque_callers`) or no function the binds resolve.
    fn hands_an_unseen_function(callee: u32, args: &[Value], env: &FnWalkEnv<'_>) -> bool {
        env.fn_values
            .calls_param
            .get(&callee)
            .into_iter()
            .flatten()
            .any(|k| {
                let Some(a) = args.get(usize::from(*k)) else {
                    return false;
                };
                match fn_arg(a, &env.fnref_targets, &|_| None) {
                    FnArg::Targets(ts) => ts.iter().any(|(t, _)| env.opaque_callers.contains(t)),
                    _ => true,
                }
            })
    }

    /// The places of this call (`callee(args)`) that a function value handed in slot `k` moves
    /// through its own parameters (`effects`, its map entries): each time the callee calls that
    /// slot, an argument that is a place of the callee's parameter is that parameter's argument
    /// here, followed by the effect's steps; one that is not ends the precision, and then every
    /// other argument of this call is moved.
    fn handed_param_effects(
        &self,
        callee: u32,
        k: u16,
        args: &[Value],
        effects: &[(u16, Vec<PlaceStep>)],
        fn_values: &FnValueCalls,
    ) -> Vec<ReplacePlace> {
        let mut out = Vec::new();
        let params = self.data.body(callee).variables.arguments();
        let every_other = |out: &mut Vec<ReplacePlace>| {
            for (i, other) in args.iter().enumerate() {
                if i != usize::from(k)
                    && let Some(base) = self.replace_place_of(other)
                {
                    push_unique(out, base);
                }
            }
        };
        for (slot, steps) in effects {
            if slot & CAPTURE_SLOT_BIT != 0 {
                continue;
            }
            for call in fn_values
                .param_calls
                .get(&(callee, k))
                .into_iter()
                .flatten()
            {
                let here = call
                    .get(usize::from(*slot))
                    .cloned()
                    .flatten()
                    .and_then(|p| {
                        let pos = params.iter().position(|&a| a == p.root)?;
                        let base = self.replace_place_of(args.get(pos)?)?;
                        Some(base.with_suffix_slice(&p.steps).with_suffix_slice(steps))
                    });
                match here {
                    Some(place) => push_unique(&mut out, place),
                    None => every_other(&mut out),
                }
            }
        }
        out
    }

    fn callref_can_reach_source(
        _fn_var: u16,
        _args: &[Value],
        _src_places: &[ReplacePlace],
        _env: &FnWalkEnv<'_>,
    ) -> bool {
        // An unresolved `fn(...)` may mutate its arguments or captured places.
        true
    }

    fn build_walk_begin_stmt(
        walk_var: u16,
        kind: &VecWalkKind,
        site: u16,
        env: &FnWalkEnv<'_>,
    ) -> Value {
        let (vec_expr, lo, hi, rev, open_hi) = match kind {
            VecWalkKind::Whole { vec_expr, rev, .. } => {
                (vec_expr.clone(), Value::Int(0), Value::Int(0), *rev, true)
            }
            VecWalkKind::Slice {
                vec_expr,
                lo_var,
                hi_var,
                rev,
                ..
            } => (
                vec_expr.clone(),
                Value::Var(*lo_var),
                Value::Var(*hi_var),
                *rev,
                false,
            ),
        };
        let mut flags: i32 = 0;
        if rev {
            flags |= 1;
        }
        if env.is_coroutine {
            flags |= 2;
        }
        if open_hi {
            flags |= 4;
        }
        v_set(
            walk_var,
            Value::Call(
                env.op_ids.begin,
                vec![
                    vec_expr,
                    lo,
                    hi,
                    Value::Int(flags),
                    Value::Int(i32::from(site)),
                ],
            ),
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "rewrites header, #last, #remove, and terminal reorders in one pass"
    )]
    fn patch_registered_walk_loop(
        &mut self,
        loop_node: &mut Value,
        walk_var: u16,
        kind: &VecWalkKind,
        fn_scope: u16,
        has_terminal_reorder: bool,
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
    ) {
        let Value::Loop(lp) = loop_node.unspan_mut() else {
            return;
        };
        if lp.operators.is_empty() {
            return;
        }
        let (vec_expr, iter_var, slice_bounds) = match kind {
            VecWalkKind::Whole {
                vec_expr, iter_var, ..
            } => (vec_expr.clone(), *iter_var, None),
            VecWalkKind::Slice {
                vec_expr,
                iter_var,
                lo_var,
                hi_var,
                ..
            } => (vec_expr.clone(), *iter_var, Some((*lo_var, *hi_var))),
        };
        let live_vec = Value::Call(env.op_ids.vec, vec![vec_expr.clone(), Value::Var(walk_var)]);
        let step_call = Value::Call(
            env.op_ids.step,
            vec![vec_expr.clone(), Value::Var(walk_var)],
        );
        let break_on_exhausted = v_if(
            Value::Call(env.op_ids.lt_int, vec![Value::Var(iter_var), Value::Int(0)]),
            v_block(vec![Value::Break(0)], Type::Void, "break"),
            Value::Null,
        );

        let patch_cursor = match kind {
            VecWalkKind::Whole { .. } => patch_whole_iter_next,
            VecWalkKind::Slice { .. } => patch_slice_vector_index,
        };
        patch_cursor(
            &mut lp.operators[0],
            iter_var,
            &vec_expr,
            &live_vec,
            step_call,
            break_on_exhausted,
            env.op_ids,
        );
        strip_redundant_vec_breaks(&mut lp.operators, iter_var, env.op_ids);

        let last_call = Value::Call(
            env.op_ids.is_last,
            vec![vec_expr.clone(), Value::Var(walk_var)],
        );
        self.follow_walk_moves(
            &mut lp.operators,
            iter_var,
            &vec_expr,
            src_places,
            env,
            fn_scope,
        );
        let mut rem_var: Option<u16> = None;
        for stmt in &mut lp.operators[1..] {
            rewrite_walk_last_in_body(stmt, iter_var, slice_bounds, &last_call, env.op_ids);
            self.rewrite_walk_remove_in_body(
                stmt,
                iter_var,
                walk_var,
                &vec_expr,
                &live_vec,
                fn_scope,
                &mut rem_var,
                env.op_ids,
            );
            if let Some(elem_db_tp) = env.cursor_elem_db_tp
                && elem_db_tp != u16::MAX
                && env.op_ids.stage_vec_rem != u32::MAX
            {
                inject_vec_stage_before_yield(
                    stmt,
                    env.op_ids.stage_vec_rem,
                    &live_vec,
                    walk_var,
                    elem_db_tp,
                );
            }
        }

        if has_terminal_reorder {
            self.insert_end_before_terminal_reorder(
                &mut lp.operators[1..],
                0,
                false,
                walk_var,
                src_places,
                env,
            );
        }
    }

    /// `@FR-I-Index` — the fix-up beside each move on the walked vector in `body`
    /// ([`Parser::follow_moves_before_the_element`]).
    fn follow_walk_moves(
        &mut self,
        ops: &mut Vec<Value>,
        iter_var: u16,
        vec_expr: &Value,
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
        fn_scope: u16,
    ) {
        let movers = self.exprs_moving_the_walked_vector(&ops[1..], src_places, vec_expr, env);
        self.follow_moves_before_the_element(ops, iter_var, vec_expr, movers, fn_scope);
    }

    /// @PLN241 P1b step b — the names of the walked vector the plain walk follows its moves
    /// by, when every move in the loop's body that reaches the walk is an insert (the value
    /// of a `Set`, as [`Parser::follow_moves_in_a_plain_walk`] rewrites it) or a removal by
    /// one of those names.  `None` keeps the table: a move of another kind (`clear`,
    /// `keep_range`, a keyed removal, another walk's `#remove`), a move of the holder or by a
    /// name the body re-binds or hands on.  A body that reads `#last` is followed too: the
    /// form has it read the cursor.  A
    /// walk over a slice (`slice`: its bounds and direction) is followed the same way; the
    /// slice's own cursor is its step's.
    fn followable_body_moves(
        &self,
        loop_node: &Value,
        iter_var: u16,
        vec_expr: &Value,
        slice: Option<((u16, u16), bool)>,
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
    ) -> Option<Vec<Value>> {
        if crate::env_once!(std::env::var("LOFT_NO_WALK_FIXUP").is_ok_and(|v| v != "0")) {
            return None;
        }
        if slice.is_some()
            && crate::env_once!(std::env::var("LOFT_NO_WALK_FIXUP_SLICE").is_ok_and(|v| v != "0"))
        {
            return None;
        }
        let Value::Loop(lp) = loop_node.unspan() else {
            return None;
        };
        let body = &lp.operators[1..];
        self.steps_plainly(&lp.operators[0], iter_var, slice, env)?;
        let movers = self.exprs_moving_the_walked_vector(body, src_places, vec_expr, env);
        let names = super::walk_follow::followable_names(body, movers, vec_expr, &self.data);
        let insert = self.data.def_nr("OpInsertVector");
        let remove = self.data.def_nr("OpRemoveVector");
        let reaches = |arg: Option<&Value>| {
            arg.and_then(|a| self.resolve_vec_place(&self.vars, a, &env.links, &env.aliases))
                .is_none_or(|p| mp_affects_walk(&p, src_places, &self.database))
        };
        let mut ok = true;
        let mut inserts = 0usize;
        let mut set_inserts = 0usize;
        for stmt in body {
            stmt.walk(&mut |n| {
                match n {
                    Value::Set(_, rhs) => {
                        if let Value::Call(d, args) = rhs.unspan()
                            && *d == insert
                            && reaches(args.first())
                            && !args
                                .first()
                                .is_some_and(|a| self.apart_by_index(a, vec_expr, body, env))
                        {
                            set_inserts += 1;
                        }
                    }
                    Value::Call(d, args) => {
                        let name = self.data.def(*d).name();
                        if *d == env.op_ids.op_remove {
                            let own = matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == iter_var);
                            if !own && reaches(args.get(1)) {
                                ok = false;
                            }
                        } else if *d == insert || *d == remove || name == "OpClearVector" {
                            if reaches(args.first())
                                && !args
                                    .first()
                                    .is_some_and(|a| self.apart_by_index(a, vec_expr, body, env))
                            {
                                if !super::walk_follow::names_walked(args.first(), &names) {
                                    ok = false;
                                }
                                if *d == insert {
                                    inserts += 1;
                                }
                            }
                        } else if name == "OpHashRemove" && reaches(args.first()) {
                            ok &= self.group_unlink_followed(
                                args,
                                slice.is_some(),
                                &names,
                                src_places,
                                env,
                            );
                        } else if matches!(
                            name,
                            "OpClear"
                                | "OpKeepRange"
                                | "OpKeepVectorRange"
                                | "OpPrependVector"
                                | "OpClearKeyed"
                                | "OpSetKeyed"
                                | "OpSortVector"
                                | "OpReverseVector"
                        ) && reaches(args.first())
                        {
                            ok = false;
                        }
                    }
                    _ => {}
                }
            });
        }
        if self.clears_and_reads_index(body, &names, iter_var, slice.map(|s| s.0), env.op_ids) {
            return None;
        }
        (ok && inserts == set_inserts && !names.is_empty()).then_some(names)
    }

    /// A `clear` leaves the plain walk before the first place, `i = -1`, where the rule has
    /// `x#index` the position x was removed at (`@FR-I-Index`): does `body` clear the walked
    /// vector and read `x#index`?  `x#remove` and `x#last` read it right (a clear leaves no
    /// element, and none ahead), and so do the walk's own end tests.
    fn clears_and_reads_index(
        &self,
        body: &[Value],
        names: &[Value],
        iter_var: u16,
        slice: Option<(u16, u16)>,
        ids: WalkOpIds,
    ) -> bool {
        let clear = self.data.def_nr("OpClearVector");
        let clears = body.iter().any(|s| {
            s.any_node(&mut |n| {
                matches!(n, Value::Call(d, a) if *d == clear
                    && super::walk_follow::names_walked(a.first(), names))
            })
        });
        // The walk's own end tests (`if len(v) <= i { break }`).
        let ends_the_walk = |s: &Value| {
            matches!(s.unspan(), Value::If(_, then_b, _)
                if matches!(then_b.unspan(), Value::Block(b) if b.name == "break"))
        };
        clears
            && body
                .iter()
                .filter(|s| !ends_the_walk(s))
                .any(|s| reads_index_beyond_remove_and_last(s, iter_var, slice, ids))
    }

    /// The expressions an insert or a removal in `body` names the walked vector by (`v`,
    /// `b.v`): its place, through the frame's links and aliases, is the walk's source
    /// (`places_match_same_vec`, as the walk's registration decides it), and the expression
    /// is the walk's own ([`Parser::names_exactly`]).  A vector built in the frame from a
    /// literal resolves to the literal's place, not to the variable's.
    ///
    /// `@FR-I-Position` — the place match alone answers which vector a move MAY be: it erases
    /// an element's index (`vv[0]` and `vv[1]` are one place), and the alias map reads a
    /// user's bind (`x = vv[1]`, a copy) as the place it was read from.  A fix-up written for
    /// a move of another vector moves the walk off its element, so a move is followed only
    /// where it names the walked vector itself; any other move that may reach the walk keeps
    /// it registered, and the table follows it.
    fn exprs_moving_the_walked_vector(
        &self,
        body: &[Value],
        src_places: &[ReplacePlace],
        vec_expr: &Value,
        env: &FnWalkEnv<'_>,
    ) -> Vec<Value> {
        let movers = [
            self.data.def_nr("OpRemoveVector"),
            self.data.def_nr("OpInsertVector"),
            self.data.def_nr("OpClearVector"),
        ];
        let hash_remove = self.data.def_nr("OpHashRemove");
        let mut out = Vec::new();
        for stmt in body {
            stmt.walk(&mut |n| {
                if let Value::Call(d, args) = n
                    && (movers.contains(d) || *d == hash_remove && self.unlinks_from_a_vector(args))
                    && let Some(vector) = args.first().map(Value::unspan)
                    && !out.contains(vector)
                    && self
                        .resolve_vec_place(&self.vars, vector, &env.links, &env.aliases)
                        .is_some_and(|p| places_match_same_vec(&p, src_places, &self.database))
                    && self.names_exactly(vector, vec_expr, body, env)
                {
                    out.push(vector.clone());
                }
            });
        }
        out
    }

    /// @PLN236 C13 step 4, P3-D39 — a walk whose callee moves are each followed in a form of the
    /// callee reads as a walk whose body makes them there: the calls are masked as those moves
    /// for the decision (`walk_follow.rs`, `walk_call_follow.rs`, `LOFT_NO_WALK_CALL_FOLLOW=1`
    /// registers it as before).  Answers the reason to decide on and, where the mask changed it,
    /// the masked loop.
    fn callee_moves_masked(
        &mut self,
        loop_node: &Value,
        kind: &VecWalkKind,
        reason: Option<&'static str>,
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
    ) -> (Option<&'static str>, Option<Value>) {
        self.walk_calls = None;
        let (vec_expr, iter_var, rev, None) = kind.parts() else {
            return (reason, None);
        };
        let Value::Loop(lp) = loop_node.unspan() else {
            return (reason, None);
        };
        let body = &lp.operators[1..];
        // A move after which every path leaves the walk reaches no step of it, and still the
        // loop variables.
        let leaves = reason.is_none() && body_without_exits(body).is_some();
        if !leaves && !matches!(reason, Some("move_callee" | "move_body_callee")) {
            return (reason, None);
        }
        // A removal whose form follows the cursor as well (`Parser::followable_call`), written
        // `OpRemoveVector(<the argument>, 0, null)`.
        let removal = |p: &Self, n: &Value| -> Option<Value> {
            let Value::Call(d, args) = n.unspan() else {
                return None;
            };
            if *rev || p.data.def(*d).name().starts_with("Op") {
                return None;
            }
            let walked: Vec<Value> = args
                .iter()
                .filter(|a| {
                    p.resolve_vec_place(&p.vars, a, &env.links, &env.aliases)
                        .is_some_and(|q| places_match_same_vec(&q, src_places, &p.database))
                        && p.names_exactly(a, vec_expr, body, env)
                })
                .map(|a| a.unspan().clone())
                .collect();
            let at = p.followable_call(*d, args, &walked)?;
            Some(Value::Call(
                p.data.def_nr("OpRemoveVector"),
                vec![args[at].clone(), Value::Int(0), Value::Null],
            ))
        };
        let walk = (vec_expr, *iter_var);
        self.note_walk_calls(body, &env.code, walk, &|p, n| removal(p, n).is_some());
        fn apply(n: &mut Value, mask: &dyn Fn(&Value) -> Option<Value>) -> bool {
            if let Some(m) = mask(n) {
                *n.unspan_mut() = m;
                return true;
            }
            let mut hit = false;
            n.for_each_child_mut(&mut |c| hit |= apply(c, mask));
            hit
        }
        let (mut masked, mut hit) = (loop_node.clone(), false);
        if let Value::Loop(lp) = masked.unspan_mut() {
            for stmt in &mut lp.operators[1..] {
                hit |= apply(stmt, &|n| {
                    removal(self, n).or_else(|| self.walk_call_as_move(n, vec_expr))
                });
            }
        }
        let mut ignored = Vec::new();
        let left = self.walk_decline_reason(&masked, kind, src_places, env, &mut ignored);
        if hit && (left == Some("move_body") || leaves && left.is_none()) {
            return (Some("move_body"), Some(masked));
        }
        self.walk_calls = None;
        (reason, None)
    }

    /// Is the step the plain form rewrites there, before anything is rewritten (a walk that
    /// falls back to the table is left as the parser wrote it)?  `Some` with the direction.
    /// A forward slice steps on its own cursor, which the form reads in place.
    fn steps_plainly(
        &self,
        header: &Value,
        iter_var: u16,
        slice: Option<((u16, u16), bool)>,
        env: &FnWalkEnv<'_>,
    ) -> Option<bool> {
        let rev = match slice {
            Some((_, rev)) => rev,
            None => {
                has_rev_init_for(iter_var, &[], env.op_ids.len_vec)
                    || header
                        .any_node(&mut |n| matches!(n, Value::Block(rb) if rb.name == "rev step"))
            }
        };
        (rev || slice.is_some()
            || super::walk_follow::has_forward_step(header, iter_var, self.data.def_nr("OpAddInt")))
        .then_some(rev)
    }

    /// `@FR-Col-Group` — may the plain walk follow `OpHashRemove(c, rec, tp)`?  A record leaves
    /// a linked group through one unlink per member.  The vector member's is followed when it
    /// names the walked vector, outside a slice (whose bound needs the true place); a keyed
    /// sibling's, at the walked vector's own depth, moves no vector.  Anything else — a
    /// removal from a keyed holder the walked vector lies in — keeps the table.
    fn group_unlink_followed(
        &self,
        args: &[Value],
        slice: bool,
        names: &[Value],
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
    ) -> bool {
        if self.unlinks_from_a_vector(args) {
            return !slice && super::walk_follow::names_walked(args.first(), names);
        }
        args.first()
            .and_then(|a| self.resolve_vec_place(&self.vars, a, &env.links, &env.aliases))
            .is_some_and(|p| places_match_same_vec(&p, src_places, &self.database))
    }

    /// Does `OpHashRemove(c, rec, tp)` unlink from a vector — a linked group's vector member —
    /// rather than from a keyed collection?  `tp` names the collection's kind.
    fn unlinks_from_a_vector(&self, args: &[Value]) -> bool {
        let Some(Value::Int(tp)) = args.get(2).map(Value::unspan) else {
            return false;
        };
        let tp = (*tp as u16) & !crate::database::CLEAR_KEYED_VIEW;
        self.database.types.get(usize::from(tp)).is_some_and(|t| {
            matches!(
                t.parts,
                crate::database::Parts::Vector(_) | crate::database::Parts::Array(_)
            )
        })
    }

    /// Does `mover` name the vector `vec_expr` walks — the same chain of field and element
    /// reads from the same root, at the same constant or the same unchanged variable index?
    /// Both are read through the compiler's views (`_vector_N`, each with one definition),
    /// `&` links and `x!`, never through a user's bind, which copies (`@C181`).  `false` for
    /// any index of another shape: the move then counts as one that may reach the walk.
    fn names_exactly(
        &self,
        mover: &Value,
        vec_expr: &Value,
        body: &[Value],
        env: &FnWalkEnv<'_>,
    ) -> bool {
        let (Some(a), Some(b)) = (
            self.walked_chain(mover, env, 0),
            self.walked_chain(vec_expr, env, 0),
        ) else {
            return false;
        };
        if a != b {
            return false;
        }
        chain_is_stable(&a, body)
    }

    /// Does `mover` name another element of the holder `vec_expr` reads its vector from: the
    /// same chain, but one element read at another constant index (`vv[0]` beside `vv[1]`),
    /// or one keyed lookup at another constant key (`h["a"]` beside `h["b"]`)?
    /// The place match erases an element's index, so such a move counts as one that may reach
    /// the walk.  It cannot while the holder keeps its elements where they are, which the walk
    /// forms ask of every move first: a move of the holder itself is not followed by them.
    fn apart_by_index(
        &self,
        mover: &Value,
        vec_expr: &Value,
        body: &[Value],
        env: &FnWalkEnv<'_>,
    ) -> bool {
        fn apart(a: &Value, b: &Value, element: &dyn Fn(u32) -> bool) -> bool {
            let (Value::Call(da, aa), Value::Call(db, ab)) = (a.unspan(), b.unspan()) else {
                return false;
            };
            if da != db || aa.len() != ab.len() || aa.is_empty() {
                return false;
            }
            // Two constants of one kind: two elements, or two records under two keys (a
            // keyed collection holds one record per key).
            let differ = match (aa.last().map(Value::unspan), ab.last().map(Value::unspan)) {
                (Some(Value::Int(x)), Some(Value::Int(y))) => x != y,
                (Some(Value::Text(x)), Some(Value::Text(y))) => x != y,
                _ => false,
            };
            if element(*da) && differ && aa[..aa.len() - 1] == ab[..ab.len() - 1] {
                return true;
            }
            aa[1..] == ab[1..] && apart(&aa[0], &ab[0], element)
        }
        let (Some(a), Some(b)) = (
            self.walked_chain(mover, env, 0),
            self.walked_chain(vec_expr, env, 0),
        ) else {
            return false;
        };
        let element = |d: u32| {
            matches!(
                self.data.def(d).name(),
                "OpGetVector" | "OpGetVectorNullable" | "OpGetRecord"
            )
        };
        if !apart(&a, &b, &element) {
            return false;
        }
        chain_is_stable(&a, body)
    }

    /// `e` as a chain of field and element reads, each view and link replaced by its one
    /// definition; `None` where an index or a step is of another shape.
    fn walked_chain(&self, e: &Value, env: &FnWalkEnv<'_>, depth: u8) -> Option<Value> {
        if depth > 16 {
            return None;
        }
        match e.unspan() {
            Value::Int(_) => Some(e.unspan().clone()),
            Value::Var(v) => {
                // A `&` bind at a collection (`bv = &buf`) is a live link to it, as a `&`
                // local of a reference type is (`@FR-B-Ref-Alias`): the same vector.
                let view = self.vars.label(*v).starts_with("_vector_")
                    || env.links.contains_key(v)
                    || self.vars.is_amp_container_link(*v);
                if view
                    && !self.vars.is_argument(*v)
                    && let [def] = super::walk_holder::definitions(&env.code, *v).as_slice()
                {
                    return self.walked_chain(def, env, depth + 1);
                }
                Some(Value::Var(*v))
            }
            Value::Block(bl)
                if bl.name == "ncr"
                    && let [Value::Set(tmp, rhs), _, tail] = bl.operators.as_slice()
                    && matches!(tail.unspan(), Value::Var(t) if t == tmp) =>
            {
                self.walked_chain(rhs, env, depth + 1)
            }
            Value::Call(d, args) if !args.is_empty() => {
                let name = self.data.def(*d).name();
                if matches!(name, "OpCreateStack" | "OpVarRef") {
                    return self.walked_chain(&args[0], env, depth + 1);
                }
                // A keyed lookup (`db.bags["a"]`) names one record while the walk runs: a key
                // field cannot be written, and a removal, replacement or clear of the keyed
                // collection is a move of the walk's holder, which keeps the table.
                if !matches!(
                    name,
                    "OpGetField"
                        | "OpGetVector"
                        | "OpGetVectorNullable"
                        | "OpVectorRef"
                        | "OpVectorRefNullable"
                        | "OpGetRecord"
                ) {
                    return None;
                }
                let mut out = Vec::with_capacity(args.len());
                out.push(self.walked_chain(&args[0], env, depth + 1)?);
                for a in &args[1..] {
                    match a.unspan() {
                        Value::Int(_) | Value::Var(_) => out.push(a.unspan().clone()),
                        Value::Text(_) if name == "OpGetRecord" => out.push(a.unspan().clone()),
                        _ => return None,
                    }
                }
                Some(Value::Call(*d, out))
            }
            _ => None,
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "rewrites own-walk OpRemove without nested-loop confusion"
    )]
    fn rewrite_walk_remove_in_body(
        &mut self,
        node: &mut Value,
        iter_var: u16,
        walk_var: u16,
        vec_expr: &Value,
        live_vec: &Value,
        fn_scope: u16,
        rem_var: &mut Option<u16>,
        ids: WalkOpIds,
    ) {
        if let Value::Call(d, args) = node.unspan()
            && *d == ids.op_remove
            && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == iter_var)
        {
            let rv = *rem_var.get_or_insert_with(|| {
                let tp = self.vars.tp(iter_var).clone();
                let v = self.vars.add_unique("walk_rem", &tp, fn_scope);
                self.vars.defined(v);
                v
            });
            let mut new_call = node.unspan().clone();
            if let Value::Call(_, cargs) = &mut new_call {
                cargs[0] = Value::Var(rv);
                if cargs.get(1) == Some(vec_expr) {
                    cargs[1] = live_vec.clone();
                }
            }
            let item_at = Value::Call(ids.item_at, vec![Value::Var(walk_var)]);
            let non_neg = Value::Call(ids.le_int, vec![Value::Int(0), Value::Var(rv)]);
            *node = Value::Insert(vec![
                v_set(rv, item_at),
                v_if(
                    non_neg,
                    v_block(vec![new_call], Type::Void, "walk remove"),
                    Value::Null,
                ),
            ]);
            return;
        }
        match node {
            Value::Span(bx) => self.rewrite_walk_remove_in_body(
                &mut bx.1, iter_var, walk_var, vec_expr, live_vec, fn_scope, rem_var, ids,
            ),
            Value::Block(bl) | Value::Loop(bl) => {
                for op in &mut bl.operators {
                    self.rewrite_walk_remove_in_body(
                        op, iter_var, walk_var, vec_expr, live_vec, fn_scope, rem_var, ids,
                    );
                }
            }
            Value::Insert(ops) | Value::Parallel(ops) | Value::Tuple(ops) => {
                for op in ops {
                    self.rewrite_walk_remove_in_body(
                        op, iter_var, walk_var, vec_expr, live_vec, fn_scope, rem_var, ids,
                    );
                }
            }
            Value::If(c, t, e) => {
                self.rewrite_walk_remove_in_body(
                    c, iter_var, walk_var, vec_expr, live_vec, fn_scope, rem_var, ids,
                );
                self.rewrite_walk_remove_in_body(
                    t, iter_var, walk_var, vec_expr, live_vec, fn_scope, rem_var, ids,
                );
                self.rewrite_walk_remove_in_body(
                    e, iter_var, walk_var, vec_expr, live_vec, fn_scope, rem_var, ids,
                );
            }
            Value::Set(_, r)
            | Value::TuplePut(_, _, r)
            | Value::Return(r)
            | Value::Drop(r)
            | Value::Yield(r) => {
                self.rewrite_walk_remove_in_body(
                    r, iter_var, walk_var, vec_expr, live_vec, fn_scope, rem_var, ids,
                );
            }
            Value::Call(d, args) => {
                if *d == ids.get_v
                    && args.first() == Some(vec_expr)
                    && args.get(2) == Some(&Value::Var(iter_var))
                {
                    args[0] = live_vec.clone();
                    args[2] = Value::Call(ids.item_at, vec![Value::Var(walk_var)]);
                }
                for a in args {
                    self.rewrite_walk_remove_in_body(
                        a, iter_var, walk_var, vec_expr, live_vec, fn_scope, rem_var, ids,
                    );
                }
            }
            Value::CallRef(_, args) => {
                for a in args {
                    self.rewrite_walk_remove_in_body(
                        a, iter_var, walk_var, vec_expr, live_vec, fn_scope, rem_var, ids,
                    );
                }
            }
            _ => {}
        }
    }

    fn insert_end_before_terminal_reorder(
        &self,
        stmts: &mut [Value],
        loop_depth: usize,
        tail_exits_walk: bool,
        walk_var: u16,
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
    ) {
        let len = stmts.len();
        for idx in 0..len {
            let rest_exits = suffix_exits_walk(&stmts[idx + 1..], loop_depth, tail_exits_walk);
            self.wrap_terminal_reorder_node(
                &mut stmts[idx],
                loop_depth,
                rest_exits,
                walk_var,
                src_places,
                env,
            );
        }
    }

    fn wrap_terminal_reorder_node(
        &self,
        node: &mut Value,
        loop_depth: usize,
        exits_after: bool,
        walk_var: u16,
        src_places: &[ReplacePlace],
        env: &FnWalkEnv<'_>,
    ) {
        match node {
            Value::Span(bx) => {
                self.wrap_terminal_reorder_node(
                    &mut bx.1,
                    loop_depth,
                    exits_after,
                    walk_var,
                    src_places,
                    env,
                );
            }
            Value::Block(bl) => {
                self.insert_end_before_terminal_reorder(
                    &mut bl.operators,
                    loop_depth,
                    exits_after,
                    walk_var,
                    src_places,
                    env,
                );
            }
            Value::Insert(ops) => {
                self.insert_end_before_terminal_reorder(
                    ops,
                    loop_depth,
                    exits_after,
                    walk_var,
                    src_places,
                    env,
                );
            }
            Value::Loop(bl) => {
                self.insert_end_before_terminal_reorder(
                    &mut bl.operators,
                    loop_depth + 1,
                    false,
                    walk_var,
                    src_places,
                    env,
                );
            }
            Value::If(_, t, e) => {
                self.wrap_terminal_reorder_node(
                    t,
                    loop_depth,
                    exits_after,
                    walk_var,
                    src_places,
                    env,
                );
                self.wrap_terminal_reorder_node(
                    e,
                    loop_depth,
                    exits_after,
                    walk_var,
                    src_places,
                    env,
                );
            }
            _ if exits_after => {
                let reordered = self.stmt_reordered_places(node, env);
                if reordered.iter().any(|rp| {
                    places_match_same_vec(rp, src_places, &self.database)
                        || self.shares_a_param_store(env.d_nr, rp, src_places)
                }) {
                    let orig = std::mem::replace(node, Value::Null);
                    let end_call = Value::Call(env.op_ids.end, vec![Value::Var(walk_var)]);
                    *node = Value::Insert(vec![end_call, orig]);
                }
            }
            _ => {}
        }
    }
}

/// The `walk switch` that rebinds `view` to the walk's own copy, somewhere in `node`.
fn switches_view(node: &Value, view: u16) -> bool {
    node.any_node(&mut |n| {
        matches!(n, Value::Block(b) if b.name == "walk switch"
            && b.operators.iter().any(|o| matches!(o.unspan(), Value::Set(v, _) if *v == view)))
    })
}

/// Park each statement marked as a replace (`walk replace` … `walk replace end`) whose switch
/// rebinds `view`: its parts move to `parked`, in source order, and an empty `walk replace
/// held` block stands in their place until [`unpark_switched_writes`].  A keyed insert keeps
/// its statement in sight and parks only the guard before each record it finishes: an insert
/// at another key still moves the records around the walked one, which the walk follows.
fn park_switched_writes(node: &mut Value, view: u16, parked: &mut Vec<Vec<Value>>) {
    let stmts = match node.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    let Some(stmts) = stmts else {
        node.unspan_mut()
            .for_each_child_mut(&mut |c| park_switched_writes(c, view, parked));
        return;
    };
    let mut i = 0;
    while i < stmts.len() {
        let start = matches!(stmts[i].unspan(), Value::Block(b) if b.name == "walk replace");
        if start
            && let Some(rel) = stmts[i + 1..]
                .iter()
                .position(|s| matches!(s.unspan(), Value::Block(b) if b.name == "walk replace end"))
            && switches_view(&stmts[i], view)
        {
            let part: Vec<Value> = stmts.drain(i..=i + 1 + rel).collect();
            parked.push(part);
            stmts.insert(i, held_place());
        } else if matches!(stmts[i].unspan(), Value::If(_, then, _)
            if matches!(then.unspan(), Value::Block(b) if b.name == "walk switch")
                && switches_view(then, view))
        {
            let guard = std::mem::replace(&mut stmts[i], held_place());
            parked.push(vec![guard]);
        } else {
            park_switched_writes(&mut stmts[i], view, parked);
        }
        i += 1;
    }
}

/// The empty block that holds a parked part's place until [`unpark_switched_writes`].
fn held_place() -> Value {
    v_block(Vec::new(), Type::Void, "walk replace held")
}

/// Put the parked parts back, in the order [`park_switched_writes`] took them.
fn unpark_switched_writes(node: &mut Value, parts: &mut std::vec::IntoIter<Vec<Value>>) {
    let stmts = match node.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => Some(&mut b.operators),
        Value::Insert(ops) => Some(ops),
        _ => None,
    };
    let Some(stmts) = stmts else {
        node.unspan_mut()
            .for_each_child_mut(&mut |c| unpark_switched_writes(c, parts));
        return;
    };
    let mut i = 0;
    while i < stmts.len() {
        if matches!(stmts[i].unspan(), Value::Block(b) if b.name == "walk replace held") {
            let part = parts.next().unwrap_or_default();
            let n = part.len();
            stmts.splice(i..=i, part);
            i += n;
        } else {
            unpark_switched_writes(&mut stmts[i], parts);
            i += 1;
        }
    }
}

/// The flag a `walk switch` of `view` sets once it switched (`__walk_rep_N`).
fn switch_flag(node: &Value, view: u16) -> Option<u16> {
    let mut flag = None;
    node.any_node(&mut |n| {
        if let Value::Block(b) = n
            && b.name == "walk switch"
            && b.operators
                .iter()
                .any(|o| matches!(o.unspan(), Value::Set(v, _) if *v == view))
        {
            flag = b.operators.iter().find_map(|o| match o.unspan() {
                Value::Set(f, one) if *f != view && matches!(one.unspan(), Value::Int(1)) => {
                    Some(*f)
                }
                _ => None,
            });
            return flag.is_some();
        }
        false
    });
    flag
}

/// The index fix-ups beside the moves the body makes by a name of the walked vector apply
/// while the walk reads that vector: after the switch the name holds the replacement and the
/// walk its copy, which nothing else moves.
fn guard_index_fixups(node: &mut Value, iter_var: u16, flag: u16, op_eq: u32) {
    if let Value::Block(b) = node.unspan_mut()
        && b.name.starts_with("walk follow")
    {
        for o in &mut b.operators {
            if matches!(o.unspan(), Value::Set(v, _) if *v == iter_var) {
                let set = std::mem::replace(o, Value::Null);
                *o = v_if(
                    Value::Call(op_eq, vec![Value::Var(flag), Value::Int(0)]),
                    set,
                    Value::Null,
                );
            }
        }
    }
    node.unspan_mut()
        .for_each_child_mut(&mut |c| guard_index_fixups(c, iter_var, flag, op_eq));
}

/// A walk on the table goes on over its copy from where its slot stands: the switch copies
/// what the slot holds (`OpWalkVec`) and moves the slot onto the copy (`OpWalkOnto`).
fn switch_onto_the_copy(
    node: &mut Value,
    view: u16,
    walk_var: u16,
    op_walk_vec: u32,
    op_onto: u32,
) {
    if let Value::Block(b) = node.unspan_mut()
        && b.name == "walk switch"
        && b.operators
            .iter()
            .any(|o| matches!(o.unspan(), Value::Set(v, _) if *v == view))
    {
        for o in &mut b.operators {
            if let Value::Call(_, args) = o.unspan_mut()
                && args.len() == 3
                && matches!(args[1].unspan(), Value::Var(v) if *v == view)
            {
                args[1] = Value::Call(op_walk_vec, vec![Value::Var(view), Value::Var(walk_var)]);
            }
        }
        b.operators.push(Value::Call(
            op_onto,
            vec![Value::Var(view), Value::Var(walk_var)],
        ));
        return;
    }
    node.unspan_mut()
        .for_each_child_mut(&mut |c| switch_onto_the_copy(c, view, walk_var, op_walk_vec, op_onto));
}

/// `LOFT_WALK_LOUD` — names every walk the compiler leaves on the walk table, at the moment it
/// decides so (@PLN241: which programs still need the table, and why).  `1` prints the line on
/// standard error; any other value is a file the line is appended to, so a test run whose many
/// processes each compile programs collects every walk in one place.  The line is
/// `reason<TAB>file:line<TAB>function<TAB>loop variable`; the reasons are those of the decline
/// census (`walk_decline_reason`).  A program served from a cache is not compiled and names
/// nothing, but the switch is in every cache key, so its first run with the switch compiles.
fn report_registered_walk(env: &FnWalkEnv<'_>, line: u32, var: &str, why: &str) {
    static LOUD: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    let Some(loud) = LOUD.get_or_init(|| {
        std::env::var("LOFT_WALK_LOUD")
            .ok()
            .filter(|v| !v.is_empty() && v != "0")
    }) else {
        return;
    };
    let text = format!(
        "{why}\t{}:{line}\t{}\t{var}\n",
        env.file.as_str(),
        env.def_name
    );
    if loud == "1" {
        eprint!("loft: walk on the table: {text}");
    } else if let Ok(mut f) = crate::file_access::open_append(loud.as_str()) {
        // One `write` per line: appends from several processes do not interleave.
        let _ = std::io::Write::write_all(&mut f, text.as_bytes());
    }
}

/// @PLN241 P1d — the values a choice argument may be (`if c { t.b } else { t.c }`): each arm
/// that is one expression, a nested choice opened in turn.  `None` for no choice, or for one
/// with an arm that does more than give a value, which stays unplaced.
/// `LOFT_NO_WALK_APART_CHOICE=1` answers `None`.
fn choice_arms(v: &Value) -> Option<Vec<Value>> {
    if crate::env_once!(std::env::var("LOFT_NO_WALK_APART_CHOICE").is_ok_and(|v| v != "0")) {
        return None;
    }
    let Value::If(_, t, e) = v.unspan() else {
        return None;
    };
    let mut out = Vec::new();
    for arm in [t, e] {
        let arm = match arm.unspan() {
            Value::Block(bl) => {
                let ops: Vec<&Value> = bl
                    .operators
                    .iter()
                    .filter(|o| !matches!(o.unspan(), Value::Line(_)))
                    .collect();
                let [one] = ops.as_slice() else {
                    return None;
                };
                (*one).clone()
            }
            other => other.clone(),
        };
        match choice_arms(&arm) {
            Some(inner) => out.extend(inner),
            None if matches!(arm.unspan(), Value::If(..)) => return None,
            None => out.push(arm),
        }
    }
    Some(out)
}

fn display_vec_name(vars: &Function, root: u16) -> &str {
    if vars.is_compiler_generated(root) {
        for u in 0..vars.count() {
            if !vars.is_compiler_generated(u) && vars.tp(u).depend().contains(&root) {
                return vars.written_name(u);
            }
        }
    }
    vars.written_name(root)
}

pub(super) fn is_stdlib_sort_fn(data: &Data, d_nr: u32) -> bool {
    let def = data.def(d_nr);
    matches!(def.def_type, DefType::Function)
        && def.position.file.as_str().ends_with("01_code.loft")
        && matches!(def.source_name(), "sort" | "sort_by")
}

fn is_stdlib_reorder_fn(data: &Data, d_nr: u32) -> bool {
    let def = data.def(d_nr);
    matches!(def.def_type, DefType::Function | DefType::Generic)
        && def.position.file.as_str().ends_with("01_code.loft")
        && matches!(def.source_name(), "sort" | "sort_by" | "reverse")
}

fn prepend_stmt_once(code: &mut Value, stmt: Value, guard_op: u32) {
    match code {
        Value::Span(bx) => prepend_stmt_once(&mut bx.1, stmt, guard_op),
        Value::Block(bl) => {
            let already = bl
                .operators
                .first()
                .is_some_and(|op| matches!(op.unspan(), Value::Call(d, _) if *d == guard_op));
            if !already {
                bl.operators.insert(0, stmt);
            }
        }
        _ => {}
    }
}

/// The variables whose store `root` may be: itself where it is a parameter or depends on
/// nothing, and what it depends on, followed the same way.  `None` past a bound.
fn store_bases(vars: &Function, root: u16) -> Option<Vec<u16>> {
    let mut out = Vec::new();
    let mut todo = vec![root];
    let mut seen = Vec::new();
    while let Some(v) = todo.pop() {
        if seen.contains(&v) {
            continue;
        }
        seen.push(v);
        if seen.len() > 32 {
            return None;
        }
        let deps = vars.tp(v).depend();
        if vars.is_argument(v) || deps.is_empty() {
            out.push(v);
        }
        todo.extend(deps);
    }
    Some(out)
}

/// The place each local of `code` is a view of, where every binding agrees.  A plain bind
/// (`c = o.items[0]!`) is no name of its place: it holds what it was bound to whatever the
/// place becomes (`@FR-B-Copy`), so a walk over `c.xs` is never read again through `o.items`.
fn collect_local_source_aliases(
    code: &Value,
    vars: &Function,
    parser: &Parser,
) -> HashMap<u16, ReplacePlace> {
    collect_places(code, vars, parser, !crate::keys::copy_rule())
}

/// The place each local of `code` was defined from, a plain bind's too: how deep the effects
/// are kept, since [`Parser::walk_source_places`] reads a walked bind where its definition is.
fn collect_definition_places(
    code: &Value,
    vars: &Function,
    parser: &Parser,
) -> HashMap<u16, ReplacePlace> {
    collect_places(code, vars, parser, true)
}

fn collect_places(
    code: &Value,
    vars: &Function,
    parser: &Parser,
    plain_binds: bool,
) -> HashMap<u16, ReplacePlace> {
    let mut out: HashMap<u16, Option<ReplacePlace>> = HashMap::default();
    code.walk(&mut |n| {
        if let Value::Set(lhs, rhs) = n
            && !vars.is_argument(*lhs)
            && !matches!(rhs.unspan(), Value::Null)
            && !super::walk_replace::is_walk_copy(rhs, vars)
            && (plain_binds || !crate::scopes::plain_bind(vars, *lhs, rhs))
        {
            let target = parser
                .replace_place_in(vars, rhs)
                .filter(|p| p.root != *lhs);
            out.entry(*lhs)
                .and_modify(|prev| {
                    if *prev != target {
                        *prev = None;
                    }
                })
                .or_insert(target);
        }
    });
    out.into_iter()
        .filter_map(|(k, v)| v.map(|p| (k, p)))
        .collect()
}

pub(super) fn resolve_full_place(
    place: &ReplacePlace,
    links: &HashMap<u16, ReplacePlace>,
    aliases: &HashMap<u16, ReplacePlace>,
) -> ReplacePlace {
    let mut cur = resolve_place_links(place, links);
    for _ in 0..8 {
        if let Some(base) = aliases.get(&cur.root) {
            if base.root == cur.root {
                break;
            }
            cur = resolve_place_links(&base.with_suffix_slice(&cur.steps), links);
        } else {
            break;
        }
    }
    cur
}

trait PlaceSuffixExt {
    fn with_suffix_slice(&self, suffix: &[PlaceStep]) -> ReplacePlace;
}

impl PlaceSuffixExt for ReplacePlace {
    fn with_suffix_slice(&self, suffix: &[PlaceStep]) -> ReplacePlace {
        let mut steps = Vec::with_capacity(self.steps.len() + suffix.len());
        steps.extend_from_slice(&self.steps);
        steps.extend_from_slice(suffix);
        ReplacePlace {
            root: self.root,
            steps,
            binds_link: self.binds_link,
        }
    }
}

fn record_param_or_capture_effect(
    d_nr: u32,
    place: &ReplacePlace,
    vars: &Function,
    max_steps: usize,
    out: &mut EffectMap,
) -> bool {
    if !vars.is_argument(place.root) {
        return false;
    }
    let (slot, rest_steps) = if vars.label(place.root) == "__closure" {
        let Some(PlaceStep::Field { offset, .. }) = place.steps.first() else {
            return false;
        };
        (CAPTURE_SLOT_BIT | *offset, place.steps[1..].to_vec())
    } else {
        let Some(pos) = vars.arguments().iter().position(|&a| a == place.root) else {
            return false;
        };
        let Ok(s) = u16::try_from(pos) else {
            return false;
        };
        (s, place.steps.clone())
    };
    record_slot_effect(d_nr, slot, rest_steps, max_steps, out)
}

/// The depth a header's walk effects keep ([`Parser::take_walk_effects`]), and the cut of a
/// build that writes or reads headers: deeper than any place a walk reads.
const FACT_STEPS: usize = 16;

/// Record that `d_nr` changes the place `rest_steps` under its parameter or capture `slot`,
/// cut at `max_steps`; whether it was new.
fn record_slot_effect(
    d_nr: u32,
    slot: u16,
    rest_steps: Vec<PlaceStep>,
    max_steps: usize,
    out: &mut EffectMap,
) -> bool {
    // `@FR-R-WalkPlain` x `@FR-F-ParamHeap` — an effect deeper than any walked place matches
    // no walk by its steps, but it still changes a store under this parameter, and another
    // parameter may name that store.  It is kept by its root, cut at the bound, which also
    // bounds the fixpoint.
    let mut rest_steps = rest_steps;
    let cut = rest_steps
        .iter()
        .position(|st| matches!(st, PlaceStep::Deeper))
        .unwrap_or(rest_steps.len())
        .min(max_steps);
    if cut < rest_steps.len() {
        rest_steps.truncate(cut);
        rest_steps.push(PlaceStep::Deeper);
    }
    let entry = (slot, rest_steps);
    let list = out.entry(d_nr).or_default();
    if list.contains(&entry) {
        false
    } else {
        list.push(entry);
        true
    }
}

fn places_match_same_vec(p: &ReplacePlace, targets: &[ReplacePlace], db: &Stores) -> bool {
    targets
        .iter()
        .any(|t| p.steps.len() == t.steps.len() && p.replaces(t, db))
}

fn mp_affects_walk(mp: &ReplacePlace, src_places: &[ReplacePlace], db: &Stores) -> bool {
    src_places.iter().any(|sp| mp.replaces(sp, db))
}

fn is_strict_holder_prefix(gp: &ReplacePlace, src_places: &[ReplacePlace], db: &Stores) -> bool {
    src_places
        .iter()
        .any(|sp| gp.steps.len() < sp.steps.len() && gp.replaces(sp, db))
}

fn suffix_exits_walk(stmts: &[Value], loop_depth: usize, tail_exits_walk: bool) -> bool {
    for s in stmts {
        if matches!(s.unspan(), Value::Line(_) | Value::Null) {
            continue;
        }
        return stmt_exits_walk(s, loop_depth);
    }
    tail_exits_walk
}

fn stmt_exits_walk(stmt: &Value, loop_depth: usize) -> bool {
    match stmt.unspan() {
        Value::Return(_) => true,
        Value::Break(n) => usize::from(*n) >= loop_depth,
        Value::Block(bl) => suffix_exits_walk(&bl.operators, loop_depth, false),
        Value::Insert(ops) => suffix_exits_walk(ops, loop_depth, false),
        Value::If(_, t, e) => stmt_exits_walk(t, loop_depth) && stmt_exits_walk(e, loop_depth),
        _ => false,
    }
}

fn find_vec_in_ref_expr(expr: &Value, ids: WalkOpIds) -> Option<Value> {
    let mut found = None;
    expr.any_node(&mut |n| {
        if let Value::Call(d, args) = n
            && (*d == ids.get_vn || *d == ids.ref_vn)
            && let Some(v) = args.first()
        {
            found = Some(v.clone());
            return true;
        }
        false
    });
    found
}

fn has_rev_init_for(iter_var: u16, preceding: &[Value], len_vec_op: u32) -> bool {
    for stmt in preceding.iter().rev() {
        let mut hit = None;
        stmt.any_node(&mut |n| {
            if let Value::Set(v, rhs) = n
                && *v == iter_var
            {
                hit =
                    Some(rhs.any_node(&mut |r| matches!(r, Value::Call(d, _) if *d == len_vec_op)));
                return true;
            }
            false
        });
        if let Some(is_rev) = hit {
            return is_rev;
        }
    }
    false
}

fn find_slice_iter_range(op: &Value, lt_int_op: u32) -> Option<(u16, bool)> {
    let mut found = None;
    op.any_node(&mut |n| {
        if let Value::Block(bl) = n
            && bl.name == "Iter range"
            && let Some(Value::Var(ivar)) = bl.operators.last().map(Value::unspan)
        {
            let rev = bl.operators.iter().any(|s| {
                matches!(
                    s.unspan(),
                    Value::If(cond, then_b, _)
                        if matches!(then_b.unspan(), Value::Break(_))
                            && matches!(cond.unspan(), Value::Call(d, _) if *d == lt_int_op)
                )
            });
            found = Some((*ivar, rev));
            return true;
        }
        false
    });
    found
}

fn patch_whole_iter_next(
    first_stmt: &mut Value,
    iter_var: u16,
    vec_expr: &Value,
    live_vec: &Value,
    step_call: Value,
    break_on_exhausted: Value,
    ids: WalkOpIds,
) {
    match first_stmt {
        Value::Span(bx) => patch_whole_iter_next(
            &mut bx.1,
            iter_var,
            vec_expr,
            live_vec,
            step_call,
            break_on_exhausted,
            ids,
        ),
        Value::Block(bl) if bl.name == "iter next" && bl.operators.len() >= 2 => {
            let mut ref_expr = bl.operators.remove(1);
            replace_vec_arg_in_read(&mut ref_expr, vec_expr, live_vec, ids);
            bl.operators = vec![v_set(iter_var, step_call), break_on_exhausted, ref_expr];
        }
        Value::Block(bl) => {
            for op in &mut bl.operators {
                patch_whole_iter_next(
                    op,
                    iter_var,
                    vec_expr,
                    live_vec,
                    step_call.clone(),
                    break_on_exhausted.clone(),
                    ids,
                );
            }
        }
        Value::Set(_, rhs) => patch_whole_iter_next(
            rhs,
            iter_var,
            vec_expr,
            live_vec,
            step_call,
            break_on_exhausted,
            ids,
        ),
        Value::Call(_, args) => {
            for a in args {
                patch_whole_iter_next(
                    a,
                    iter_var,
                    vec_expr,
                    live_vec,
                    step_call.clone(),
                    break_on_exhausted.clone(),
                    ids,
                );
            }
        }
        Value::If(_, t, e) => {
            patch_whole_iter_next(
                t,
                iter_var,
                vec_expr,
                live_vec,
                step_call.clone(),
                break_on_exhausted.clone(),
                ids,
            );
            patch_whole_iter_next(
                e,
                iter_var,
                vec_expr,
                live_vec,
                step_call,
                break_on_exhausted,
                ids,
            );
        }
        _ => {}
    }
}

fn patch_slice_vector_index(
    first_stmt: &mut Value,
    iter_var: u16,
    vec_expr: &Value,
    live_vec: &Value,
    step_call: Value,
    break_on_exhausted: Value,
    ids: WalkOpIds,
) {
    match first_stmt {
        Value::Span(bx) => patch_slice_vector_index(
            &mut bx.1,
            iter_var,
            vec_expr,
            live_vec,
            step_call,
            break_on_exhausted,
            ids,
        ),
        Value::Block(bl) if bl.name == "Vector Index" => {
            for op in &mut bl.operators {
                replace_vec_arg_in_read(op, vec_expr, live_vec, ids);
                replace_iter_range_block(
                    op,
                    iter_var,
                    step_call.clone(),
                    break_on_exhausted.clone(),
                );
            }
        }
        Value::Block(bl) => {
            for op in &mut bl.operators {
                patch_slice_vector_index(
                    op,
                    iter_var,
                    vec_expr,
                    live_vec,
                    step_call.clone(),
                    break_on_exhausted.clone(),
                    ids,
                );
            }
        }
        Value::Set(_, rhs) => patch_slice_vector_index(
            rhs,
            iter_var,
            vec_expr,
            live_vec,
            step_call,
            break_on_exhausted,
            ids,
        ),
        Value::Call(_, args) => {
            for a in args {
                patch_slice_vector_index(
                    a,
                    iter_var,
                    vec_expr,
                    live_vec,
                    step_call.clone(),
                    break_on_exhausted.clone(),
                    ids,
                );
            }
        }
        Value::If(_, t, e) => {
            patch_slice_vector_index(
                t,
                iter_var,
                vec_expr,
                live_vec,
                step_call.clone(),
                break_on_exhausted.clone(),
                ids,
            );
            patch_slice_vector_index(
                e,
                iter_var,
                vec_expr,
                live_vec,
                step_call,
                break_on_exhausted,
                ids,
            );
        }
        _ => {}
    }
}

fn replace_vec_arg_in_read(node: &mut Value, vec_expr: &Value, live_vec: &Value, ids: WalkOpIds) {
    match node {
        Value::Span(bx) => replace_vec_arg_in_read(&mut bx.1, vec_expr, live_vec, ids),
        Value::Call(d, args) => {
            if (*d == ids.get_vn || *d == ids.ref_vn || *d == ids.get_v || *d == ids.ref_v)
                && args.first() == Some(vec_expr)
            {
                args[0] = live_vec.clone();
                for a in &mut args[1..] {
                    replace_vec_arg_in_read(a, vec_expr, live_vec, ids);
                }
                return;
            }
            for a in args {
                replace_vec_arg_in_read(a, vec_expr, live_vec, ids);
            }
        }
        Value::Block(bl) => {
            for op in &mut bl.operators {
                replace_vec_arg_in_read(op, vec_expr, live_vec, ids);
            }
        }
        Value::If(c, t, e) => {
            replace_vec_arg_in_read(c, vec_expr, live_vec, ids);
            replace_vec_arg_in_read(t, vec_expr, live_vec, ids);
            replace_vec_arg_in_read(e, vec_expr, live_vec, ids);
        }
        Value::Set(_, rhs) => replace_vec_arg_in_read(rhs, vec_expr, live_vec, ids),
        Value::Tuple(items) | Value::Insert(items) => {
            for it in items {
                replace_vec_arg_in_read(it, vec_expr, live_vec, ids);
            }
        }
        _ => {}
    }
}

fn replace_iter_range_block(
    node: &mut Value,
    iter_var: u16,
    step_call: Value,
    break_on_exhausted: Value,
) {
    match node {
        Value::Span(bx) => {
            replace_iter_range_block(&mut bx.1, iter_var, step_call, break_on_exhausted);
        }
        Value::Block(bl) if bl.name == "Iter range" => {
            bl.operators = vec![
                v_set(iter_var, step_call),
                break_on_exhausted,
                Value::Var(iter_var),
            ];
        }
        Value::Block(bl) => {
            for op in &mut bl.operators {
                replace_iter_range_block(
                    op,
                    iter_var,
                    step_call.clone(),
                    break_on_exhausted.clone(),
                );
            }
        }
        Value::Call(_, args) | Value::Tuple(args) | Value::Insert(args) => {
            for a in args {
                replace_iter_range_block(
                    a,
                    iter_var,
                    step_call.clone(),
                    break_on_exhausted.clone(),
                );
            }
        }
        Value::If(c, t, e) => {
            replace_iter_range_block(c, iter_var, step_call.clone(), break_on_exhausted.clone());
            replace_iter_range_block(t, iter_var, step_call.clone(), break_on_exhausted.clone());
            replace_iter_range_block(e, iter_var, step_call, break_on_exhausted);
        }
        Value::Set(_, rhs) => {
            replace_iter_range_block(rhs, iter_var, step_call, break_on_exhausted);
        }
        _ => {}
    }
}

fn strip_redundant_vec_breaks(lp_ops: &mut Vec<Value>, iter_var: u16, ids: WalkOpIds) {
    let is_iter_break = |s: &Value| -> bool {
        let Value::If(cond, then_b, else_b) = s.unspan() else {
            return false;
        };
        if !matches!(else_b.unspan(), Value::Null) {
            return false;
        }
        let breaks_loop = match then_b.unspan() {
            Value::Break(0) => true,
            Value::Block(bl) => matches!(bl.operators.as_slice(), [Value::Break(0)]),
            _ => false,
        };
        if !breaks_loop {
            return false;
        }
        match cond.unspan() {
            Value::Call(d, args) if *d == ids.le_int && args.len() == 2 => {
                matches!(args[0].unspan(), Value::Call(ld, _) if *ld == ids.len_vec)
                    && matches!(args[1].unspan(), Value::Var(v) if *v == iter_var)
            }
            Value::Call(d, args) if *d == ids.lt_int && args.len() == 2 => {
                matches!(args[0].unspan(), Value::Var(v) if *v == iter_var)
                    && matches!(args[1].unspan(), Value::Int(0))
            }
            _ => false,
        }
    };
    let k = 1;
    while k < lp_ops.len() {
        if is_iter_break(&lp_ops[k]) {
            lp_ops.remove(k);
            continue;
        }
        if let Value::Insert(inner) = &mut lp_ops[k] {
            inner.retain(|x| !is_iter_break(x));
            if inner.is_empty() {
                lp_ops.remove(k);
                continue;
            }
        }
        break;
    }
}

fn rewrite_walk_last_in_body(
    node: &mut Value,
    iter_var: u16,
    slice_bounds: Option<(u16, u16)>,
    last_call: &Value,
    ids: WalkOpIds,
) {
    if is_whole_walk_last_expr(node, iter_var, ids)
        || slice_bounds.is_some_and(|(lo, hi)| is_slice_walk_last_expr(node, iter_var, lo, hi, ids))
    {
        *node = last_call.clone();
        return;
    }
    match node {
        Value::Span(bx) => {
            rewrite_walk_last_in_body(&mut bx.1, iter_var, slice_bounds, last_call, ids);
        }
        Value::Block(bl) | Value::Loop(bl) => {
            for op in &mut bl.operators {
                rewrite_walk_last_in_body(op, iter_var, slice_bounds, last_call, ids);
            }
        }
        Value::Insert(ops)
        | Value::Parallel(ops)
        | Value::Tuple(ops)
        | Value::Call(_, ops)
        | Value::CallRef(_, ops) => {
            for op in ops {
                rewrite_walk_last_in_body(op, iter_var, slice_bounds, last_call, ids);
            }
        }
        Value::If(c, t, e) => {
            rewrite_walk_last_in_body(c, iter_var, slice_bounds, last_call, ids);
            rewrite_walk_last_in_body(t, iter_var, slice_bounds, last_call, ids);
            rewrite_walk_last_in_body(e, iter_var, slice_bounds, last_call, ids);
        }
        Value::Set(_, r)
        | Value::TuplePut(_, _, r)
        | Value::Return(r)
        | Value::Drop(r)
        | Value::Yield(r) => {
            rewrite_walk_last_in_body(r, iter_var, slice_bounds, last_call, ids);
        }
        _ => {}
    }
}

/// Does `node` read the walk's index `i` other than as `x#remove`'s place or in `x#last`?
fn reads_index_beyond_remove_and_last(
    node: &Value,
    iter_var: u16,
    slice: Option<(u16, u16)>,
    ids: WalkOpIds,
) -> bool {
    let last = match slice {
        None => is_whole_walk_last_expr(node, iter_var, ids),
        Some((lo, hi)) => is_slice_walk_last_expr(node, iter_var, lo, hi, ids),
    };
    if last {
        return false;
    }
    match node {
        Value::Var(v) => *v == iter_var,
        Value::Call(d, args)
            if *d == ids.op_remove
                && matches!(args.first().map(Value::unspan), Some(Value::Var(v)) if *v == iter_var) =>
        {
            args[1..]
                .iter()
                .any(|a| reads_index_beyond_remove_and_last(a, iter_var, slice, ids))
        }
        _ => {
            let mut found = false;
            node.for_each_child(&mut |c| {
                found = found || reads_index_beyond_remove_and_last(c, iter_var, slice, ids);
            });
            found
        }
    }
}

/// Does every variable `chain` reads hold the same value through `body`: none is assigned
/// there?
fn chain_is_stable(chain: &Value, body: &[Value]) -> bool {
    let mut stable = true;
    chain.walk(&mut |n| {
        if let Value::Var(v) = n
            && body.iter().any(|s| {
                s.any_node(
                    &mut |m| matches!(m, Value::Set(x, _) | Value::TuplePut(x, _, _) if x == v),
                )
            })
        {
            stable = false;
        }
    });
    stable
}

fn is_whole_walk_last_expr(node: &Value, iter_var: u16, ids: WalkOpIds) -> bool {
    let Value::If(cond, then_b, else_b) = node.unspan() else {
        return false;
    };
    if !matches!(then_b.unspan(), Value::Boolean(true)) {
        return false;
    }
    let Value::Call(cd, cargs) = cond.unspan() else {
        return false;
    };
    if *cd != ids.lt_int || cargs.len() != 2 || !matches!(cargs[1].unspan(), Value::Int(0)) {
        return false;
    }
    let Value::Call(ed, eargs) = else_b.unspan() else {
        return false;
    };
    if *ed != ids.le_int || eargs.len() != 2 {
        return false;
    }
    if !matches!(eargs[0].unspan(), Value::Call(ld, _) if *ld == ids.len_vec) {
        return false;
    }
    cargs[0] == eargs[1] && cargs[0].any_node(&mut |n| matches!(n, Value::Var(v) if *v == iter_var))
}

fn is_slice_walk_last_expr(
    node: &Value,
    iter_var: u16,
    lo_var: u16,
    hi_var: u16,
    ids: WalkOpIds,
) -> bool {
    let Value::Call(d, args) = node.unspan() else {
        return false;
    };
    if args.len() != 2 {
        return false;
    }
    // `_slice_hi_*` is never named by user code inside the body; its `<=` test is `x#last`
    // (whether the RHS is `ivar + 1` or `_next_*`).
    if *d == ids.le_int && matches!(args[0].unspan(), Value::Var(v) if *v == hi_var) {
        return true;
    }
    if *d == ids.lt_int
        && matches!(args[1].unspan(), Value::Var(v) if *v == lo_var)
        && (args[0].any_node(&mut |n| matches!(n, Value::Var(v) if *v == iter_var))
            || matches!(args[0].unspan(), Value::Var(v) if *v != lo_var && *v != hi_var))
    {
        return true;
    }
    false
}

fn inject_vec_stage_before_yield(
    node: &mut Value,
    op_stage: u32,
    live_vec: &Value,
    walk_var: u16,
    elem_db_tp: u16,
) {
    match node {
        Value::Span(bx) => {
            inject_vec_stage_before_yield(&mut bx.1, op_stage, live_vec, walk_var, elem_db_tp);
        }
        Value::Yield(_) => {
            let orig = std::mem::replace(node, Value::Null);
            let stage = Value::Call(
                op_stage,
                vec![
                    live_vec.clone(),
                    Value::Var(walk_var),
                    Value::Int(i32::from(elem_db_tp)),
                ],
            );
            *node = Value::Insert(vec![stage, orig]);
        }
        other => other.for_each_child_mut(&mut |child| {
            inject_vec_stage_before_yield(child, op_stage, live_vec, walk_var, elem_db_tp);
        }),
    }
}

/// @PLN241 P1b, `@FR-R-WalkPlain` — the walk's body with every statement after which each path
/// leaves the walk taken out (`None` where there is none), for reading what can reach its next
/// step.  Such a statement runs, and then the function returns before the walk steps again, so
/// a move it makes reaches no step: `v.remove(i); return;`, or `return []` written into the
/// return buffer the walk reads.  A statement that holds a `break` or `continue` is never taken
/// out whole, since it may jump back to the next step; its blocks are read instead.
/// `LOFT_NO_WALK_EXIT=1` reads the whole body.
fn body_without_exits(body: &[Value]) -> Option<Vec<Value>> {
    if crate::env_once!(std::env::var("LOFT_NO_WALK_EXIT").is_ok_and(|v| v != "0")) {
        return None;
    }
    let mut out = body.to_vec();
    strip_exits(&mut out).then_some(out)
}

/// Take out each statement of `ops` that every path after it leaves by `return`, and look
/// inside the others.  Answers whether anything was taken out.
fn strip_exits(ops: &mut [Value]) -> bool {
    let mut changed = false;
    for k in 0..ops.len() {
        if !has_jump(&ops[k]) && seq_leaves(&ops[k + 1..]) {
            ops[k] = Value::Null;
            changed = true;
        } else {
            changed |= strip_exits_in(&mut ops[k]);
        }
    }
    changed
}

/// The statement sequences under `v`: a block's, an inlined block's, a loop body's.  Every
/// sequence is read with nothing assumed after it, so a statement inside one is taken out only
/// where its own sequence returns after it — whatever the enclosing statement does next.
fn strip_exits_in(v: &mut Value) -> bool {
    let mut changed = false;
    match v.unspan_mut() {
        Value::Block(b) | Value::Loop(b) => changed |= strip_exits(&mut b.operators),
        Value::Insert(ops) => changed |= strip_exits(ops),
        other => other.for_each_child_mut(&mut |c| changed |= strip_exits_in(c)),
    }
    changed
}

/// Every path through `ops`, run in order, reaches a `return` before any `break` or `continue`.
/// The fallback answers no: a statement this does not read as leaving (a loop, a call, an
/// expression) may finish normally, and a jump before the return may reach the next step.
fn seq_leaves(ops: &[Value]) -> bool {
    for s in ops {
        if always_leaves(s) {
            return true;
        }
        if has_jump(s) {
            return false;
        }
    }
    false
}

/// `v` returns on every path: a `return`, a block whose statements do, an `if` whose two
/// branches do.  Anything else may finish normally, so it answers no.
fn always_leaves(v: &Value) -> bool {
    match v.unspan() {
        Value::Return(_) => true,
        Value::Block(b) => seq_leaves(&b.operators),
        Value::Insert(ops) => seq_leaves(ops),
        Value::If(c, t, e) => !has_jump(c) && always_leaves(t) && always_leaves(e),
        _ => false,
    }
}

/// `v` holds a `break` or `continue` anywhere, in an inner loop too: read as one that may jump
/// to the walk's next step, the refusing direction.
fn has_jump(v: &Value) -> bool {
    v.any_node(&mut |n| matches!(n, Value::Break(_) | Value::Continue(_)))
}
