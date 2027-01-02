// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker: a placed callee's body facts

//! What a caller reads of a callee's BODY, carried for a callee placed from its header
//! (@PLN249 B10).
//!
//! A file built on its own holds the bodies of its own functions only; every other file's
//! functions are placed from their headers, a declaration and no code.  A caller's checks and
//! lowering ask questions of a callee's body — does it swap the record its `&` parameter links,
//! does a sub-rule stay pure, does it grow what it is handed — and a placed callee must answer
//! them as its body did where it was compiled, or a file built alone means something else than
//! the same file in the whole build.  Each such question is one [`FACTS`] entry: a name, and
//! the answer of one function as text, computed where the body is (`headers::write`) and read
//! back where it is not ([`placed_fact`]).  A header carries every entry as `@fact`, and the
//! API stamp folds every entry in, so a body edit that changes an answer rebuilds the callers
//! and one that does not leaves them.
//!
//! An answer that names a definition writes it `#<number>`: the header renumbers it to its own
//! and back, and drops a fact naming a definition of another file.
//!
//! An answer that is absent is the answer `compute` gives as `None`: each entry says which
//! answer that is, and it is the conservative one where there is a choice.

use crate::data::Data;
use crate::database::Stores;

/// A sub-rule's callee is pure for backtracking (`par_safety::sub_rule_is_pure`): present
/// when it is.
pub(crate) const FACT_SUB_RULE_PURE: &str = "sub_rule_pure";
/// The function grows what it is handed by appends alone (`link_reaim::callee_appends_only`):
/// present when it does.
pub(crate) const FACT_APPENDS_ONLY: &str = "appends_only";
/// The function hands back a store its own callee delivered, not one built into its buffer
/// (`parser::control::forwards_foreign_store`): present when it does.
pub(crate) const FACT_FORWARDS_FOREIGN: &str = "forwards_foreign";
/// The `&` parameters a call swaps (`nested_ref_args::swap_facts`): their numbers.
pub(crate) const FACT_SWAPS: &str = "swaps";
/// The `&` record parameters a call writes whole, and how
/// (`nested_ref_args::whole_written_ref_params`): `p:i` into the place, `p:s` a swap.
pub(crate) const FACT_WHOLE_REF: &str = "whole_ref";
/// What a call does to the places of its parameters, closed over what it hands them on to
/// (`disturbance::disturbed_params_map`).
pub(crate) const FACT_DISTURBS: &str = "disturbs";
/// The parameters already dead where a call disturbs a place, per place
/// (`reshape_refusals::dead_at_facts`).
pub(crate) const FACT_DEAD_AT: &str = "dead_at";
/// The parameters a body writes with a compound operator, `<attribute>:<operator>`
/// (`Data::compound_place_params`).
pub(crate) const FACT_COMPOUND: &str = "compound";
/// Where inside its parameter a place-returning function's answer lies
/// (`use_analysis::return_places_fact`).
pub(crate) const FACT_RETURN_PLACES: &str = "return_places";
/// The references a call stores from one parameter into another
/// (`stored_refs::ParamPair`, closed over calls).
pub(crate) const FACT_STORED_PAIRS: &str = "stored_pairs";
/// The parent writes a `par` worker reaches through a call, per tainted parameter
/// (`par_writes::par_write_facts`).
pub(crate) const FACT_PAR_WRITE: &str = "par_write";
/// The `&` parameters a call removes from, closed over calls
/// (`disturbance::removed_params_map`).
pub(crate) const FACT_REMOVES: &str = "removes";

/// The parameters the function hands to a call through a function value, itself or through a
/// callee (`use_analysis::hands_to_a_value_call`): which function runs is no fact of its body,
/// so the caller counts what it handed over as written (`@FR-B-Copy`).
pub(crate) const FACT_HANDS_ON: &str = "hands_on";

/// The parameters the function can tell from a copy of them with nothing written, itself or
/// through a callee: by an identity test or by reading a file in them
/// (`tells_copy`).  A plain bind handed there takes its copy (`@FR-B-Copy`).
pub(crate) const FACT_TELLS_COPY: &str = "tells_copy";

/// A call of the function may run code no body names (`use_analysis::runs_unseen_code`,
/// `@FR-B-Copy`).  Absent: it runs only what the bodies below it name.
pub(crate) const FACT_RUNS_UNSEEN: &str = "runs_unseen";
/// The function has no form that takes its `&` parameters as store places, itself or through a
/// callee (`c::place_form::carries_none`): present when it has none.
pub(crate) const FACT_NO_PLACE_FORM: &str = "no_place_form";
/// The `&` parameters a body reassigns whole, its own statements only
/// (`view_walk::reassigned_ref_params`).
pub(crate) const FACT_REASSIGNS_REF: &str = "reassigns_ref";
/// The function writes every field of the return buffer it is handed before it answers it
/// (`complete_writes::buffer_complete`, `@FR-R-CompleteWrite`), so a caller's element handed as
/// that buffer needs no prefill.  Absent: it may leave a field.
pub(crate) const FACT_BUFFER_COMPLETE: &str = "buffer_complete";
/// Where a call may fill the caller's own record through the hidden return buffer
/// (`rebind_place::rebind_safe_fact`, `@FR-R-Rebind`): `<k>:<n>` per parameter `k` (`-`: none),
/// safe asked up to `n` callees deep.  Absent: the callee is not read, as one with no body.
pub(crate) const FACT_REBIND_SAFE: &str = "rebind_safe";
/// The function's return class off its body as parsed (`use_analysis::pin_return_classes`),
/// `<kind>:<base>` as `use_analysis::own_code` writes it.  Absent: the pass did not pin it.
pub(crate) const FACT_RETURN_CLASS: &str = "return_class";
/// The closure records a factory's answer holds a frame of
/// (`capture_takeover::frame_records`), each as `#<definition>`.
pub(crate) const FACT_FRAME_RECORDS: &str = "frame_records";
/// The parameters a function hands to one whose closure it answers as its own
/// (`capture_takeover::handed_on`): `<parameter>:#<definition>:<its parameter>`.
pub(crate) const FACT_HANDED_ON: &str = "handed_on";
/// The parameters whose closure another parameter's one calls after a call
/// (`outlived_closures::held_by`): `<parameter>:<the one that holds it>:<1 for the closure itself>`.
pub(crate) const FACT_HELD_BY: &str = "held_by";
/// The hidden return buffer a function writes as a literal on every exit
/// (`place_result::callee_writes_buffer_at_every_exit`): its number.
pub(crate) const FACT_WRITES_BUFFER: &str = "writes_buffer";
/// The function parameters a function keeps or yields, closed over calls
/// (`parser::closure_flow::closure_keeps`): `k<p>` and `y<p>`.
pub(crate) const FACT_KEEPS_CLOSURE: &str = "keeps_closure";
/// The function's answer is never the null sentinel
/// (`opt::non_sentinel::callee_returns_non_sentinel`): present when it is not.
pub(crate) const FACT_RETURNS_NON_SENTINEL: &str = "returns_non_sentinel";
/// What `@FR-R-HostStore` reads of a callee: which of its parameters, or its hidden buffer
/// alone, every answer names, and which of those it rebinds (`host_store::host_answers_fact`).
pub(crate) const FACT_HOST_ANSWERS: &str = "host_answers";
/// The parameters whose vector a body writes, and at which depths of the walk below an append
/// (`args::vector_writes_fact`): `<parameter>:<depths>`.
pub(crate) const FACT_VECTOR_WRITES: &str = "vector_writes";
/// The function got its text buffer after the second pass, when its callers were already read
/// ([`crate::data::LateText::encode`]).
pub(crate) const FACT_LATE_TEXT: &str = "late_text";
/// The hidden return buffer whose offered record a function keeps
/// (`place_result::callee_keeps_an_offered_record`): its number.
pub(crate) const FACT_KEEPS_OFFERED: &str = "keeps_offered";
/// What a function reorders, moves and grows through its parameters, for the walks of its
/// callers (`parser::walk_position`, `@FR-R-WalkPlain`).
pub(crate) const FACT_WALK_EFFECTS: &str = "walk_effects";
/// Running the function has no effect but its answer (`args::place_call_repeats`, `@FR-E-Place`).
/// Absent: it may have one.
pub(crate) const FACT_ONLY_READS: &str = "only_reads";
/// Whether a function may be handed its caller's place as its return buffer, for `(R-Place)`
/// (`parser::buffer_exits`): `fills` when every exit answers the buffer, `exits` when some exit
/// answers a store the caller never owns; absent when it may not be placed.
pub(crate) const FACT_BUFFER_EXITS: &str = "buffer_exits";
/// A function with a hidden return buffer mints into none of its arguments, so a caller may
/// hand it the field its answer goes to (`opt::hoist::fills_its_buffer`, `@FR-R-ElemFirst`):
/// present when it does not.
pub(crate) const FACT_FILLS_BUFFER: &str = "fills_buffer";
/// The refusal a C build meets in a function's reach, closed over calls: `<native>: <why>`, a
/// body-less native's own refusal (`c::native_refusal`) as the one-unit build words it.  A
/// per-file build does not write a function no program reaches that has one, and a program
/// that reaches it placed is refused as the one-unit build refuses it (`c::emit_per_file`).
pub(crate) const FACT_C_REFUSES: &str = "c_refuses";

/// The tuple parameters a function takes by pointer in C, their positions: three or more
/// scalar members the body only reads, in a function with no apart twin
/// (`value_record::tuple_read_params`, `@FR-R-ValueRecord`'s pointer clause).  A caller writes
/// its argument and the prototype by this answer, which must be the one the function's own
/// unit was written by: C does not check a call against a definition in another unit.
/// Absent: every tuple goes by value.
pub(crate) const FACT_TUPLE_READS: &str = "tuple_reads";

/// The hidden return buffer of `d` for which `answer` holds, as a list.
fn buffer_where(cx: &FactCx, d: u32, answer: fn(&Data, u32, usize) -> bool) -> Option<String> {
    let b = cx.data.def(d).hidden_return_buffer_attr()?;
    answer(cx.data, d, b).then(|| b.to_string())
}

/// What one header write computes once for every function it asks: the whole-program
/// summaries, each function's answer as text, by fact name.  It holds `data` shared, so the
/// callee facts every fact asks (what a function writes through, its ownership answers) are
/// computed once for the program, as the lints have them (loft#2620): lazily, on the first
/// read, through the spans it holds open.
pub(crate) struct FactCx<'a> {
    pub data: &'a Data,
    pub stores: &'a Stores,
    hooks: FactHooks,
    all: std::collections::HashMap<&'static str, std::collections::HashMap<u32, String>>,
    _spans: [crate::data::ScopedSpan; 4],
    /// The parameter walks over one header pass (`headers::params_of`), one per kind.
    pub(crate) param_walks: [crate::parser::ParamWalk; 3],
}

/// The facts whose answer a layer above this one computes, handed in by the driver
/// (the driver's `fact_hooks`): the scope pass may not name the optimiser or the lowering.
#[derive(Clone, Copy)]
pub struct FactHooks {
    /// Does the function answer a non-sentinel value on every exit?
    pub returns_non_sentinel: fn(&Data, u32) -> bool,
    /// `opt::hoist::fills_its_buffer`, for [`FACT_FILLS_BUFFER`].
    pub fills_its_buffer: fn(&Data, u32) -> bool,
    /// [`FACT_TUPLE_READS`] of every function with a body here.
    pub tuple_reads: fn(&Data, &Stores) -> std::collections::HashMap<u32, String>,
    /// Why a C build refuses a body-less native, if it does (`c::native_refusal`).
    pub native_refusal: fn(&Data, u32) -> Option<String>,
    /// `c::place_form::carries_none`, for [`FACT_NO_PLACE_FORM`].
    pub no_place_form: fn(&Data, u32) -> bool,
}

impl<'a> FactCx<'a> {
    #[must_use]
    pub(crate) fn new(data: &'a Data, stores: &'a Stores, hooks: FactHooks) -> FactCx<'a> {
        let (bodies, droppable) = crate::use_analysis::ownership_memo_scope(data);
        FactCx {
            data,
            stores,
            hooks,
            all: std::collections::HashMap::new(),
            param_walks: Default::default(),
            _spans: [
                crate::parser::param_writes_summary_lazy(data),
                crate::use_analysis::written_params_summary_lazy(data),
                bodies,
                droppable,
            ],
        }
    }
}

/// How a fact is computed: for one function, or for every function at once (a summary closed
/// over the call graph, which a header write computes once).
pub(crate) enum Compute {
    One(fn(&FactCx, u32) -> Option<String>),
    All(fn(&FactCx) -> std::collections::HashMap<u32, String>),
}

/// One carried fact: its name, and how its answer for a loft function is found.
pub(crate) struct Fact {
    pub name: &'static str,
    pub compute: Compute,
}

/// The suffix of a fact's answer for the body as parsed, carried beside the final body's
/// answer when the two differ.  A reader in the parser reads a callee's body as the parse left
/// it, before the scope pass rewrites it (a plain bind becomes the copy it owns there); a
/// reader in the scope pass and after reads the final body — and one fact can have readers in
/// both (`disturbed_params_map` answers the parser's reshape refusals and the scope pass).
/// The parse answer is `=<answer>`, or `-` for the absent one.
pub(crate) const PARSED: &str = "@p";

fn flag(on: bool) -> Option<String> {
    on.then(String::new)
}

fn list(ps: impl Iterator<Item = u16>) -> Option<String> {
    let v: Vec<String> = ps.map(|p| p.to_string()).collect();
    (!v.is_empty()).then(|| v.join(" "))
}

/// Every fact a header carries, in the order it writes them.
pub(crate) const FACTS: &[Fact] = &[
    Fact {
        name: FACT_SUB_RULE_PURE,
        compute: Compute::One(|cx, d| flag(super::par_safety::sub_rule_is_pure(cx.data, d))),
    },
    Fact {
        name: FACT_APPENDS_ONLY,
        compute: Compute::One(|cx, d| {
            flag(super::link_reaim::callee_appends_only(
                cx.data,
                d,
                &mut std::collections::HashMap::default(),
            ))
        }),
    },
    Fact {
        name: FACT_FORWARDS_FOREIGN,
        compute: Compute::One(|cx, d| {
            flag(crate::parser::control::forwards_foreign_store(cx.data, d))
        }),
    },
    Fact {
        name: FACT_SWAPS,
        compute: Compute::All(|cx| super::nested_ref_args::swap_facts(cx.data)),
    },
    Fact {
        name: FACT_WHOLE_REF,
        compute: Compute::All(|cx| super::nested_ref_args::whole_ref_facts(cx.data)),
    },
    Fact {
        name: FACT_DISTURBS,
        compute: Compute::All(|cx| super::disturbance::disturbs_facts(cx.data, cx.stores)),
    },
    Fact {
        name: FACT_RETURN_PLACES,
        compute: Compute::One(|cx, d| crate::use_analysis::return_places_fact(cx.data, d)),
    },
    Fact {
        name: FACT_COMPOUND,
        compute: Compute::One(|cx, d| {
            let mut es: Vec<(usize, &String)> = cx
                .data
                .compound_place_params
                .iter()
                .filter(|((f, _), _)| *f == d)
                .map(|((_, at), op)| (*at, op))
                .collect();
            es.sort_unstable();
            let es: Vec<String> = es.iter().map(|(at, op)| format!("{at}:{op}")).collect();
            (!es.is_empty()).then(|| es.join(" "))
        }),
    },
    Fact {
        name: FACT_DEAD_AT,
        compute: Compute::All(|cx| super::reshape_refusals::dead_at_facts(cx.data, cx.stores)),
    },
    Fact {
        name: FACT_STORED_PAIRS,
        compute: Compute::All(|cx| super::stored_refs::pair_facts(cx.data, cx.stores)),
    },
    Fact {
        name: FACT_REASSIGNS_REF,
        compute: Compute::One(|cx, d| {
            let mut ps: Vec<u16> = super::view_walk::reassigned_ref_params(cx.data, d)
                .into_iter()
                .collect();
            ps.sort_unstable();
            list(ps.into_iter())
        }),
    },
    Fact {
        name: FACT_FRAME_RECORDS,
        compute: Compute::One(|cx, d| {
            let rs: Vec<String> = crate::capture_takeover::frame_records(cx.data, d)
                .into_iter()
                .map(|r| format!("#{r}"))
                .collect();
            (!rs.is_empty()).then(|| rs.join(" "))
        }),
    },
    Fact {
        name: FACT_HELD_BY,
        compute: Compute::One(|cx, d| {
            let hs: Vec<String> = super::outlived_closures::held_by(cx.data, d)
                .into_iter()
                .map(|h| format!("{}:{}:{}", h.closure, h.holder, u8::from(h.itself)))
                .collect();
            (!hs.is_empty()).then(|| hs.join(" "))
        }),
    },
    Fact {
        name: FACT_HANDED_ON,
        compute: Compute::One(|cx, d| {
            let rs: Vec<String> = crate::capture_takeover::handed_on(cx.data, d)
                .into_iter()
                .map(|(p, g, q)| format!("{p}:#{g}:{q}"))
                .collect();
            (!rs.is_empty()).then(|| rs.join(" "))
        }),
    },
    Fact {
        name: FACT_BUFFER_COMPLETE,
        compute: Compute::One(|cx, d| {
            (cx.data.def(d).hidden_return_buffer_attr().is_some()
                && crate::complete_writes::buffer_complete(cx.data, cx.stores, d))
            .then(|| "1".to_string())
        }),
    },
    Fact {
        name: FACT_RETURN_CLASS,
        compute: Compute::One(|cx, d| {
            let (k, b) = cx.data.pinned_classes.get(&d)?;
            Some(format!("{k}:{b}"))
        }),
    },
    Fact {
        name: FACT_REBIND_SAFE,
        compute: Compute::One(|cx, d| crate::rebind_place::rebind_safe_fact(cx.data, cx.stores, d)),
    },
    Fact {
        name: FACT_LATE_TEXT,
        compute: Compute::One(|cx, d| cx.data.late_text.get(&d).map(crate::data::LateText::encode)),
    },
    Fact {
        name: FACT_WRITES_BUFFER,
        compute: Compute::One(|cx, d| {
            buffer_where(
                cx,
                d,
                crate::place_result::callee_writes_buffer_at_every_exit,
            )
        }),
    },
    Fact {
        name: FACT_KEEPS_OFFERED,
        compute: Compute::One(|cx, d| {
            buffer_where(cx, d, crate::place_result::callee_keeps_an_offered_record)
        }),
    },
    Fact {
        name: FACT_HOST_ANSWERS,
        compute: Compute::One(|cx, d| crate::host_store::host_answers_fact(cx.data, d)),
    },
    Fact {
        name: FACT_VECTOR_WRITES,
        compute: Compute::One(|cx, d| super::args::vector_writes_fact(cx.data, d)),
    },
    Fact {
        name: FACT_WALK_EFFECTS,
        compute: Compute::One(|cx, d| cx.data.walk_effects.get(&d).cloned()),
    },
    Fact {
        name: FACT_ONLY_READS,
        compute: Compute::One(|cx, d| super::args::only_reads(cx.data, d).then(|| "1".to_string())),
    },
    Fact {
        name: FACT_BUFFER_EXITS,
        compute: Compute::One(|cx, d| {
            // Asked of the finished program: every body is final.
            match crate::parser::expressions::buffer_exits(
                cx.data,
                cx.stores,
                d,
                &mut Vec::new(),
                &|_| true,
            ) {
                Some(false) => Some("fills".to_string()),
                Some(true) => Some("exits".to_string()),
                None => None,
            }
        }),
    },
    Fact {
        name: FACT_FILLS_BUFFER,
        compute: Compute::One(|cx, d| {
            flag(
                cx.data.def(d).hidden_return_buffer_attr().is_some()
                    && (cx.hooks.fills_its_buffer)(cx.data, d),
            )
        }),
    },
    Fact {
        name: FACT_RETURNS_NON_SENTINEL,
        compute: Compute::One(|cx, d| flag((cx.hooks.returns_non_sentinel)(cx.data, d))),
    },
    Fact {
        name: FACT_TUPLE_READS,
        compute: Compute::All(|cx| (cx.hooks.tuple_reads)(cx.data, cx.stores)),
    },
    Fact {
        name: FACT_KEEPS_CLOSURE,
        compute: Compute::One(|cx, d| crate::parser::closure_keeps_fact(cx.data, d)),
    },
    Fact {
        name: FACT_HANDS_ON,
        compute: Compute::One(|cx, d| list(crate::use_analysis::hand_ons(cx.data, d).into_iter())),
    },
    Fact {
        name: FACT_TELLS_COPY,
        compute: Compute::One(|cx, d| {
            list(crate::use_analysis::told_params(cx.data, d).into_iter())
        }),
    },
    Fact {
        name: FACT_RUNS_UNSEEN,
        compute: Compute::One(|cx, d| flag(crate::use_analysis::runs_unseen_code(cx.data, d))),
    },
    Fact {
        name: FACT_NO_PLACE_FORM,
        compute: Compute::One(|cx, d| flag((cx.hooks.no_place_form)(cx.data, d))),
    },
    Fact {
        name: FACT_REMOVES,
        compute: Compute::All(|cx| super::disturbance::removes_facts(cx.data)),
    },
    Fact {
        name: FACT_PAR_WRITE,
        compute: Compute::All(|cx| super::par_writes::par_write_facts(cx.data)),
    },
    Fact {
        name: FACT_C_REFUSES,
        compute: Compute::All(c_refuses_facts),
    },
];

/// [`FACT_C_REFUSES`] for every function: a native's own refusal, a placed function's carried
/// answer, and each caller the first answer among its callees, to a fixed point.  A standard
/// library native and a `#c` binding are written by other means than a refused native is.
fn c_refuses_facts(cx: &FactCx) -> std::collections::HashMap<u32, String> {
    let data = cx.data;
    let mut answers = std::collections::HashMap::new();
    for d in 0..data.definitions() {
        let def = data.def(d);
        let def_body = data.body(d);
        if def.is_stdlib() || def.is_c_binding(def_body) {
            continue;
        }
        if let Some(why) = (cx.hooks.native_refusal)(data, d) {
            answers.insert(d, format!("{}: {why}", def.original_name()));
        } else if let Some(Some(answer)) = placed_fact(data, d, FACT_C_REFUSES) {
            answers.insert(d, answer.to_string());
        }
    }
    if answers.is_empty() {
        return answers;
    }
    let callees: Vec<std::collections::HashSet<u32>> = (0..data.definitions())
        .map(|d| crate::call_graph::callees(data, d))
        .collect();
    loop {
        let mut grew = false;
        for d in 0..data.definitions() {
            if answers.contains_key(&d) {
                continue;
            }
            // The least answer, so the fact is the same whatever order the callees are in.
            if let Some(answer) = callees[d as usize]
                .iter()
                .filter_map(|c| answers.get(c))
                .min()
                .cloned()
            {
                answers.insert(d, answer);
                grew = true;
            }
        }
        if !grew {
            return answers;
        }
    }
}

/// The registered name `name` reads as, so a map can key by it.
pub(crate) fn fact_name(name: &str) -> Option<&'static str> {
    FACTS.iter().find(|f| f.name == name).map(|f| f.name)
}

/// Every fact of loft function `d`, by name, in [`FACTS`] order; an absent answer is left out.
/// Where the body as parsed answered otherwise ([`snapshot_parse_facts`]), its answer follows
/// under the name with [`PARSED`].
pub(crate) fn facts_of(cx: &mut FactCx, d: u32) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for f in FACTS {
        let answer = answer_of(cx, f, d);
        // The return class is the body's as parsed, and has no other answer.
        if cx.data.parse_facts_taken && f.name != FACT_RETURN_CLASS {
            let parsed = cx.data.parse_facts.get(&(d, f.name));
            if parsed != answer.as_ref() {
                let p = parsed.map_or_else(|| "-".to_string(), |a| format!("={a}"));
                out.push((format!("{}{PARSED}", f.name), p));
            }
        }
        if let Some(a) = answer {
            out.push((f.name.to_string(), a));
        }
    }
    out
}

fn answer_of(cx: &mut FactCx, f: &Fact, d: u32) -> Option<String> {
    match f.compute {
        Compute::One(one) => one(cx, d),
        Compute::All(all) => {
            if !cx.all.contains_key(f.name) {
                let every = all(cx);
                cx.all.insert(f.name, every);
            }
            cx.all[f.name].get(&d).cloned()
        }
    }
}

/// Take every fact of every function with a body here, before the scope pass: the answers a
/// header written at the end of the compile carries for the parse's readers (@PLN249 B10).
pub fn snapshot_parse_facts(data: &mut Data, stores: &Stores, hooks: FactHooks) {
    let mut taken = std::collections::HashMap::new();
    {
        let mut cx = FactCx::new(data, stores, hooks);
        for d in 0..data.definitions() {
            if !data.has_loft_body(d) {
                continue;
            }
            for f in FACTS {
                if let Some(a) = answer_of(&mut cx, f, d) {
                    taken.insert((d, f.name), a);
                }
            }
        }
    }
    data.parse_facts = taken;
    // The non-null answers kept while the facts were taken are about the bodies as parsed; the
    // final facts read the final bodies.
    data.nn_memo = crate::data::PassAny::default();
    data.parse_facts_taken = true;
    data.parse_bodies = (0..data.definitions())
        .filter(|&d| data.body_carried(d) && *data.body(d).code() != crate::data::Value::Null)
        .map(|d| {
            let before = data.templates_before_late_text.get(&d).cloned();
            let body = before.unwrap_or_else(|| {
                (
                    data.body(d).code().clone(),
                    data.body(d).variables().clone(),
                )
            });
            (d, body)
        })
        .collect();
}

/// A callee placed from its header answers `name` as its header says — before the scope pass
/// as its body as parsed did, where that differs: `None` when `d` is not
/// placed (ask its body), `Some(None)` when its header holds no answer (the absent one),
/// `Some(Some(text))` otherwise.
#[must_use]
#[expect(
    clippy::option_option,
    reason = "three answers a caller tells apart: ask the body, the header's absent answer, the answer"
)]
pub(crate) fn placed_fact<'d>(data: &'d Data, d: u32, name: &str) -> Option<Option<&'d str>> {
    if !data.bodied_elsewhere.contains(&d) {
        return None;
    }
    let name = fact_name(name)?;
    if !data.scoped
        && let Some(parsed) = data.parsed_facts_elsewhere.get(&(d, name))
    {
        return Some(parsed.as_deref());
    }
    Some(data.facts_elsewhere.get(&(d, name)).map(String::as_str))
}

/// [`placed_fact`] read as a list of parameter numbers.
#[must_use]
pub(crate) fn placed_params(data: &Data, d: u32, name: &str) -> Option<Vec<u16>> {
    placed_fact(data, d, name).map(|a| {
        a.map(|t| t.split(' ').filter_map(|p| p.parse().ok()).collect())
            .unwrap_or_default()
    })
}
