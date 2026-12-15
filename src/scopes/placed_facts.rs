// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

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
/// The `&` parameters a call swaps (`nested_ref_args::swaps_ref_param`): their numbers.
pub(crate) const FACT_SWAPS: &str = "swaps";
/// The `&` record parameters a call writes whole, and how
/// (`nested_ref_args::whole_written_ref_params`): `p:i` into the place, `p:s` a swap.
pub(crate) const FACT_WHOLE_REF: &str = "whole_ref";
/// What a call does to the places of its parameters, closed over what it hands them on to
/// (`disturbance::disturbed_params_map`).
pub(crate) const FACT_DISTURBS: &str = "disturbs";
/// The references a call stores from one parameter into another
/// (`stored_refs::ParamPair`, closed over calls).
pub(crate) const FACT_STORED_PAIRS: &str = "stored_pairs";
/// The parent writes a `par` worker reaches through a call, per tainted parameter
/// (`par_writes::par_write_facts`).
pub(crate) const FACT_PAR_WRITE: &str = "par_write";
/// The `&` parameters a call removes from, closed over calls
/// (`disturbance::removed_params_map`).
pub(crate) const FACT_REMOVES: &str = "removes";
/// The `&` parameters a body reassigns whole, its own statements only
/// (`view_walk::reassigned_ref_params`).
pub(crate) const FACT_REASSIGNS_REF: &str = "reassigns_ref";
/// The closure records a factory's answer holds a frame of
/// (`capture_takeover::frame_records`), each as `#<definition>`.
pub(crate) const FACT_FRAME_RECORDS: &str = "frame_records";
/// The hidden return buffer a function writes as a literal on every exit
/// (`place_result::callee_writes_buffer_at_every_exit`): its number.
pub(crate) const FACT_WRITES_BUFFER: &str = "writes_buffer";
/// The function parameters a function keeps or yields, closed over calls
/// (`parser::closure_flow::closure_keeps`): `k<p>` and `y<p>`.
pub(crate) const FACT_KEEPS_CLOSURE: &str = "keeps_closure";
/// The hidden return buffer whose offered record a function keeps
/// (`place_result::callee_keeps_an_offered_record`): its number.
pub(crate) const FACT_KEEPS_OFFERED: &str = "keeps_offered";

/// The hidden return buffer of `d` for which `answer` holds, as a list.
fn buffer_where(cx: &FactCx, d: u32, answer: fn(&Data, u32, usize) -> bool) -> Option<String> {
    let b = cx.data.def(d).hidden_return_buffer_attr()?;
    answer(cx.data, d, b).then(|| b.to_string())
}

/// What one header write computes once for every function it asks: the whole-program
/// summaries, each function's answer as text, by fact name.
pub(crate) struct FactCx<'a> {
    pub data: &'a Data,
    pub stores: &'a Stores,
    all: std::collections::HashMap<&'static str, std::collections::HashMap<u32, String>>,
}

impl<'a> FactCx<'a> {
    #[must_use]
    pub(crate) fn new(data: &'a Data, stores: &'a Stores) -> FactCx<'a> {
        FactCx {
            data,
            stores,
            all: std::collections::HashMap::new(),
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
    /// When the body is read: the moment the whole build's consumer reads it.
    pub phase: Phase,
    pub compute: Compute,
}

/// When a fact reads a body.  A consumer in the parser reads a callee's body as the parse left
/// it, before the scope pass rewrites it (a plain bind becomes the copy it owns there); a
/// consumer in the scope pass and after reads it later.  A header write takes each fact at its
/// consumer's moment: a `Parse` fact from the snapshot taken before the scope pass
/// ([`snapshot_parse_facts`]).
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Phase {
    Parse,
    Final,
}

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
        phase: Phase::Parse,
        compute: Compute::One(|cx, d| flag(super::par_safety::sub_rule_is_pure(cx.data, d))),
    },
    Fact {
        name: FACT_APPENDS_ONLY,
        phase: Phase::Final,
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
        phase: Phase::Parse,
        compute: Compute::One(|cx, d| {
            flag(crate::parser::control::forwards_foreign_store(cx.data, d))
        }),
    },
    Fact {
        name: FACT_SWAPS,
        phase: Phase::Final,
        compute: Compute::One(|cx, d| {
            let n = u16::try_from(cx.data.def(d).attributes().len()).unwrap_or(0);
            list((0..n).filter(|&p| super::nested_ref_args::swaps_ref_param(cx.data, d, p)))
        }),
    },
    Fact {
        name: FACT_WHOLE_REF,
        phase: Phase::Final,
        compute: Compute::All(|cx| super::nested_ref_args::whole_ref_facts(cx.data)),
    },
    Fact {
        name: FACT_DISTURBS,
        phase: Phase::Final,
        compute: Compute::All(|cx| super::disturbance::disturbs_facts(cx.data, cx.stores)),
    },
    Fact {
        name: FACT_STORED_PAIRS,
        phase: Phase::Parse,
        compute: Compute::All(|cx| super::stored_refs::pair_facts(cx.data, cx.stores)),
    },
    Fact {
        name: FACT_REASSIGNS_REF,
        phase: Phase::Final,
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
        phase: Phase::Final,
        compute: Compute::One(|cx, d| {
            let rs: Vec<String> = crate::capture_takeover::frame_records(cx.data, d)
                .into_iter()
                .map(|r| format!("#{r}"))
                .collect();
            (!rs.is_empty()).then(|| rs.join(" "))
        }),
    },
    Fact {
        name: FACT_WRITES_BUFFER,
        phase: Phase::Final,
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
        phase: Phase::Final,
        compute: Compute::One(|cx, d| {
            buffer_where(cx, d, crate::place_result::callee_keeps_an_offered_record)
        }),
    },
    Fact {
        name: FACT_KEEPS_CLOSURE,
        phase: Phase::Parse,
        compute: Compute::One(|cx, d| crate::parser::closure_keeps_fact(cx.data, d)),
    },
    Fact {
        name: FACT_REMOVES,
        phase: Phase::Final,
        compute: Compute::All(|cx| super::disturbance::removes_facts(cx.data)),
    },
    Fact {
        name: FACT_PAR_WRITE,
        phase: Phase::Parse,
        compute: Compute::One(|cx, d| super::par_writes::par_write_facts(cx.data, d)),
    },
];

/// The registered name `name` reads as, so a map can key by it.
pub(crate) fn fact_name(name: &str) -> Option<&'static str> {
    FACTS.iter().find(|f| f.name == name).map(|f| f.name)
}

/// Every fact of loft function `d`, by name, in [`FACTS`] order; an absent answer is left out.
pub(crate) fn facts_of(cx: &mut FactCx, d: u32) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    for f in FACTS {
        let answer = if f.phase == Phase::Parse && cx.data.parse_facts_taken {
            cx.data.parse_facts.get(&(d, f.name)).cloned()
        } else {
            answer_of(cx, f, d)
        };
        if let Some(a) = answer {
            out.push((f.name, a));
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

/// Take every `Parse` fact of every function with a body here, before the scope pass: what a
/// header written at the end of the compile carries for them (@PLN249 B10).
pub fn snapshot_parse_facts(data: &mut Data, stores: &Stores) {
    let mut taken = std::collections::HashMap::new();
    {
        let mut cx = FactCx::new(data, stores);
        for d in 0..data.definitions() {
            if !data.has_loft_body(d) {
                continue;
            }
            for f in FACTS.iter().filter(|f| f.phase == Phase::Parse) {
                if let Some(a) = answer_of(&mut cx, f, d) {
                    taken.insert((d, f.name), a);
                }
            }
        }
    }
    data.parse_facts = taken;
    data.parse_facts_taken = true;
    data.parse_bodies = (0..data.definitions())
        .filter(|&d| data.body_travels(d) && *data.def(d).code() != crate::data::Value::Null)
        .map(|d| {
            (
                d,
                (data.def(d).code().clone(), data.def(d).variables().clone()),
            )
        })
        .collect();
}

/// A callee placed from its header answers `name` as its header says: `None` when `d` is not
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
