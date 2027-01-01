// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @I58 — `@FR-E-Place`, `@FR-F-Order` — the followed form of a function that another file can
//! call (`<name>@pl_<parameter>f<offset>…i`).
//!
//! A call that moves the list a written place lies in is pointed at a form of the function that
//! follows the element.  In a per-file build that function may stand in a file built apart.  Its
//! header says which lists it moves; the caller's file then ASKS for the form of one
//! place ([`Parser::ask_of`]), and the file that owns the function makes it and answers what the
//! call does to the element.  The asks and the answers lie beside each header
//! (`program_asks`): the build adds the asks up for each owner and builds a file again whose asks
//! or answers are others than the ones it was built with.
//!
//! A file's forms are then the asks, in any build: where every file is read together an ask is
//! answered from the body at hand, by the same rules.  The body of a form is filled in when every
//! function of the pass has been followed ([`Parser::fill_forms`]), so that it is the same
//! whichever function asked first.

use super::{
    DefType, Effect, FOLLOWED_ELSEWHERE, Follow, Handed, HashSet, Kinds, Level, NOT_ANSWERED,
    OTHER_FILE, Ops, Parser, PlaceStep, Stopped, Value, WHY, enabled, spelled, written_params,
};
use crate::data::Ask;
use crate::program_asks::UNANSWERED;
use crate::scopes::{FACT_WALK_EFFECTS, placed_fact};
use std::collections::{BTreeMap, HashMap, VecDeque};

/// The answer that a call of the function moves nothing of the place.
const STAYS: &str = "-";
/// The answer that it moves the place in a way no form follows.
const UNFOLLOWED: &str = "!";

/// What the files of this process asked of each other's functions, and the forms still to fill.
#[derive(Default)]
pub(crate) struct Forms {
    /// The function whose code is being followed.
    caller: u32,
    /// The written places are followed, after the walks.
    writes: bool,
    /// What each function asked (of which function, which place, in which pass), and the answer
    /// once the pass is done ([`Parser::close_asks`]).
    asked: BTreeMap<(u32, u32, String, bool), String>,
    known: HashMap<(u32, String), String>,
    /// The asks being answered, the outer ones first.
    open: Vec<(u32, String)>,
    /// The answers that rest on one still open: where functions call each other in a circle each
    /// is read again with what the round before found ([`Forms::assumed`]), until a round finds
    /// the same.
    found: BTreeMap<(u32, String), String>,
    assumed: BTreeMap<(u32, String), String>,
    /// What was answered since the innermost open ask began rests on an open one.
    rests: bool,
    /// The answers of each placed file.
    told: HashMap<u16, HashMap<Ask, String>>,
    unfilled: VecDeque<(u32, u32, String)>,
}

impl Parser {
    /// Is the followed form of `d` made for any file that asks?
    pub(super) fn form_is_shared(&self, d: u32) -> bool {
        let def = self.data.def(d);
        self.data.per_file
            && matches!(def.def_type, DefType::Function)
            && def.type_params.is_empty()
            && !def.is_stdlib()
            && !def.is_made_for_calls()
            && self.data.callable_elsewhere(d)
    }

    /// The code followed from here on is that of `d`; which it was before.
    pub(in crate::parser) fn follow_for(&mut self, d: u32) -> u32 {
        std::mem::replace(&mut self.forms.get_mut().caller, d)
    }

    /// What `d` does to the lists in its parameters, as its header says it, empty where it moves
    /// none: `None` where nothing says so.
    pub(super) fn moves_fact(&self, d: u32) -> Option<&str> {
        // A form moves what its function moves.
        let mut of = d;
        if self.data.def(of).is_list_form() {
            let def = self.data.def(of);
            let plain = def.name().split("@pl_").next().unwrap_or_default();
            of = (self.data).source_nr(def.source, &crate::data::made_key(plain, def.made));
            if of == u32::MAX {
                return None;
            }
        }
        if self.data.bodied_elsewhere.contains(&of) {
            return placed_fact(&self.data, of, FACT_WALK_EFFECTS).map(Option::unwrap_or_default);
        }
        Some(self.data.walk_effects.get(&of).map_or("", String::as_str))
    }

    /// The place below the parameters `handed`, as an ask spells it: for each parameter its
    /// number, the steps, how each element is found (`i`, or its keys) and how many of the
    /// place's elements lie before it.
    fn ask_of(&self, handed: &[Handed]) -> String {
        let first = handed.iter().map(|h| h.from).min().unwrap_or(0);
        let one = |h: &Handed| {
            let levels: Vec<String> = (h.below.levels.iter())
                .map(|l| {
                    if l.index.is_some() {
                        return "i".to_string();
                    }
                    let keys: Vec<String> = l.keys.iter().map(|k| self.key_text(k)).collect();
                    format!("k{}", keys.join(","))
                })
                .collect();
            format!(
                "{}={}={}={}",
                h.param,
                self.steps_text(&h.below.steps),
                levels.join(";"),
                h.from - first
            )
        };
        let all: Vec<String> = handed.iter().map(one).collect();
        all.join(" ")
    }

    /// A key as an ask spells it, its kind first; `x` where its value is not known.
    fn key_text(&self, key: &Value) -> String {
        match key.unspan() {
            Value::Int(k) => format!("i{k}"),
            Value::Long(k) => format!("l{k}"),
            Value::Enum(k, tp) => match self.database.types.get(usize::from(*tp)) {
                Some(of) if !of.name.contains([' ', ',', ';', '=']) => format!("e{k}.{}", of.name),
                _ => "x".to_string(),
            },
            Value::Boolean(b) => format!("b{}", u8::from(*b)),
            Value::Text(t) => {
                let hex: Vec<String> = t.bytes().map(|b| format!("{b:02x}")).collect();
                format!("t{}", hex.concat())
            }
            _ => "x".to_string(),
        }
    }

    /// [`Self::key_text`] read back; a key that is not known is one no move is judged by.
    fn key_of(&self, text: &str) -> Value {
        let (kind, rest) = text.split_at_checked(1).unwrap_or(("x", ""));
        let key = match kind {
            "i" => rest.parse().ok().map(Value::Int),
            "l" => rest.parse().ok().map(Value::Long),
            "e" => rest.split_once('.').and_then(|(k, of)| {
                let tp = self.database.name(of);
                (tp != u16::MAX).then_some(Value::Enum(k.parse().ok()?, tp))
            }),
            "b" => Some(Value::Boolean(rest == "1")),
            "t" => {
                let bytes: Option<Vec<u8>> = (0..rest.len() / 2)
                    .map(|i| u8::from_str_radix(rest.get(2 * i..2 * i + 2)?, 16).ok())
                    .collect();
                bytes
                    .and_then(|b| String::from_utf8(b).ok())
                    .map(Value::Text)
            }
            _ => None,
        };
        key.unwrap_or(Value::Null)
    }

    /// [`Self::ask_of`] read back; `None` where a part of it is not known here.
    fn handed_of(&self, ask: &str) -> Option<Vec<Handed>> {
        ask.split(' ')
            .map(|one| {
                let mut parts = one.split('=');
                let param = parts.next()?.parse().ok()?;
                let steps = self.steps_of(parts.next()?);
                let mut found = parts.next()?.split(';');
                let from = parts.next()?.parse().ok()?;
                let mut levels = Vec::new();
                for (pos, s) in steps.iter().enumerate() {
                    match s {
                        PlaceStep::Deeper => return None,
                        PlaceStep::Element => {
                            let how = found.next()?;
                            let index = u16::try_from(levels.len()).ok()?;
                            levels.push(Level {
                                pos,
                                index: (how == "i").then_some(u16::MAX - 1 - index),
                                keys: (how.strip_prefix('k').into_iter())
                                    .flat_map(|k| k.split(','))
                                    .filter(|k| !k.is_empty())
                                    .map(|k| self.key_of(k))
                                    .collect(),
                                written: None,
                            });
                        }
                        _ => {}
                    }
                }
                Some(Handed {
                    param,
                    below: Follow {
                        root: param,
                        steps,
                        levels,
                    },
                    from,
                    conds: Vec::new(),
                })
            })
            .collect()
    }

    /// What a call of the shared function `d` does to the place it is `handed`.
    pub(super) fn shared_effect(
        &self,
        d: u32,
        numbers: &[Option<i32>],
        handed: &[Handed],
    ) -> Result<Effect, Stopped> {
        let def = self.data.def(d);
        if numbers.len() != def.attributes().len() {
            return Err("a function called with other parameters than it has");
        }
        let answer = self.answer(d, &self.ask_of(handed))?;
        if answer == UNFOLLOWED {
            return Err(FOLLOWED_ELSEWHERE);
        }
        if answer == UNANSWERED {
            return Err(NOT_ANSWERED);
        }
        let (kinds, at) = answer.split_once(' ').unwrap_or((&answer, ""));
        let has = |c: char| kinds.contains(c);
        let again = has('a');
        if has('-') {
            let mut out = Effect::default();
            out.kinds.again = again;
            return Ok(out);
        }
        let at = match at.split_at_checked(1) {
            Some(("=", k)) => k.parse().ok(),
            Some(("@", p)) => (p.parse().ok()).and_then(|p: usize| numbers.get(p).copied()?),
            _ => None,
        };
        if handed.len() > 1 && handed.iter().any(|h| !h.conds.is_empty()) {
            return Err("two ways to the list");
        }
        Self::answer_beside_a_move(def, handed)?;
        Ok(Effect {
            moves: true,
            ends: has('e'),
            takes: at.is_some() && at == handed[0].below.levels[0].written,
            shifts: if has('2') { 2 } else { 1 },
            kinds: Kinds {
                insert: has('i'),
                remove: has('r'),
                reverse: has('v'),
                renew: has('w'),
                again,
            },
        })
    }

    /// The answer to `ask` of `d`: of its file's header, or of its body, noted for the file that
    /// is being followed.
    fn answer(&self, d: u32, ask: &str) -> Result<String, Stopped> {
        let key = (d, ask.to_string());
        let known = {
            let mut forms = self.forms.borrow_mut();
            let asked = (forms.caller, d, key.1.clone(), forms.writes);
            forms.asked.entry(asked).or_default();
            forms.known.get(&key).cloned()
        };
        if let Some(known) = known {
            Ok(known)
        } else if self.data.placed_sources.contains(&self.data.def(d).source) {
            Ok(self.told(d, ask))
        } else {
            self.answer_of_body(d, ask)
        }
    }

    /// Gives each ask of the pass that ends its answer.
    fn close_asks(&mut self) {
        let forms = self.forms.get_mut();
        let writes = forms.writes;
        let open: Vec<_> = (forms.asked.keys())
            .filter(|k| k.3 == writes)
            .cloned()
            .collect();
        for ask in open {
            self.follow_for(ask.0);
            let answer = self.answer(ask.1, &ask.2);
            let answer = answer.unwrap_or_else(|_| UNFOLLOWED.to_string());
            self.forms.get_mut().asked.insert(ask, answer);
        }
    }

    /// What the placed file of `d` answered beside its header.
    fn told(&self, d: u32, place: &str) -> String {
        let def = self.data.def(d);
        if !self.forms.borrow().told.contains_key(&def.source) {
            let told = self.headers_dir.as_ref().map_or_else(HashMap::new, |dir| {
                crate::program_asks::answers_of(dir, &self.data, def.source)
            });
            self.forms.borrow_mut().told.insert(def.source, told);
        }
        let key = Ask {
            function: def.name().to_string(),
            place: place.to_string(),
            writes: self.forms.borrow().writes,
        };
        let forms = self.forms.borrow();
        let told = forms.told[&def.source].get(&key);
        told.map_or_else(|| UNANSWERED.to_string(), String::clone)
    }

    /// The answer the body of `d` gives: a letter for each kind of move ([`Kinds`]), `e` where the
    /// element may be gone, `2` for more than one move, and behind it which element is removed:
    /// `=<position>`, or `@<parameter>` that gives it.
    fn answer_of_body(&self, d: u32, ask: &str) -> Result<String, Stopped> {
        // A form moves what its function moves; its own body may not be there yet.
        let mut of = d;
        while self.data.def(of).is_list_form() {
            of = self.data.twins.origin_of(of);
        }
        if matches!(self.data.body(of).code.unspan(), Value::Null) {
            return Err(OTHER_FILE);
        }
        let key = (d, ask.to_string());
        let (caller, outer) = {
            let mut forms = self.forms.borrow_mut();
            let at_hand = if forms.open.contains(&key) {
                // Reached before: what it moves counts, and may be made once more.
                let said = forms.assumed.get(&key).cloned();
                Some(said.unwrap_or_else(|| format!("{STAYS}a")))
            } else {
                forms.found.get(&key).cloned()
            };
            if let Some(answer) = at_hand {
                forms.rests = true;
                return Ok(answer);
            }
            forms.open.push(key.clone());
            let outer = std::mem::replace(&mut forms.rests, false);
            (std::mem::replace(&mut forms.caller, d), outer)
        };
        let answer = loop {
            let answer = self.body_answer(of, ask);
            let mut forms = self.forms.borrow_mut();
            let Ok(text) = &answer else {
                forms.found.clear();
                break answer;
            };
            if !forms.rests {
                forms.known.insert(key.clone(), text.clone());
                break answer;
            }
            forms.found.insert(key.clone(), text.clone());
            if forms.open.len() > 1 {
                break answer;
            }
            let found = std::mem::take(&mut forms.found);
            if found == forms.assumed {
                forms.assumed.clear();
                forms.known.extend(found);
                break answer;
            }
            forms.assumed = found;
            forms.rests = false;
        };
        let mut forms = self.forms.borrow_mut();
        forms.open.pop();
        forms.caller = caller;
        if forms.open.is_empty() {
            forms.rests = false;
            forms.assumed.clear();
        } else {
            forms.rests |= outer;
        }
        answer
    }

    fn body_answer(&self, d: u32, ask: &str) -> Result<String, Stopped> {
        let Some(mut handed) = self.handed_of(ask) else {
            return Ok(UNFOLLOWED.to_string());
        };
        let none = vec![None; self.data.def(d).attributes().len()];
        let effect = |numbers: &[Option<i32>], handed: &[Handed]| {
            self.body_effect(d, numbers, handed, &mut HashSet::new())
        };
        let e = match effect(&none, &handed) {
            Ok(e) => e,
            Err(OTHER_FILE) => return Err(OTHER_FILE),
            Err(NOT_ANSWERED) => return Ok(UNANSWERED.to_string()),
            Err(_) => return Ok(UNFOLLOWED.to_string()),
        };
        let Kinds {
            insert,
            remove,
            reverse,
            renew,
            again,
        } = e.kinds;
        let mut out: String = [
            (!e.moves, '-'),
            (insert, 'i'),
            (remove, 'r'),
            (reverse, 'v'),
            (renew, 'w'),
            (again, 'a'),
            (e.ends, 'e'),
            (again || e.shifts > 1, '2'),
        ]
        .into_iter()
        .filter_map(|(on, c)| on.then_some(c))
        .collect();
        // A write is lost where the one move takes the element the program named.
        let one = handed.len() == 1 && handed[0].below.levels.len() == 1;
        if !(one && e.moves && e.ends && e.shifts == 1) || again {
            return Ok(out);
        }
        let mut takes = |at: i32, numbers: &[Option<i32>]| {
            handed[0].below.levels[0].written = Some(at);
            effect(numbers, &handed).is_ok_and(|e| e.takes)
        };
        // A number no program is likely to write stands for the argument.
        for p in 0..written_params(self.data.def(d)) {
            let mut given = none.clone();
            given[p] = Some(i32::MAX - 1);
            if takes(i32::MAX - 1, &given) {
                out = format!("{out} @{p}");
                return Ok(out);
            }
        }
        let def_body = self.data.body(d);
        let body = self.body_facts(&def_body.variables, &def_body.code);
        let mut at = None;
        def_body.code.walk(&mut |n| {
            if let Value::Call(op, args) = n
                && let Some(nth) = match self.op_name(*op) {
                    "OpRemoveVector" | "OpGetVector" | "OpGetVectorNullable" => Some(2),
                    "OpVectorRef" | "OpVectorRefNullable" => Some(1),
                    _ => None,
                }
                && let Some(k) = args.get(nth).and_then(|k| match k.unspan() {
                    Value::Int(k) => Some(*k),
                    Value::Var(v) => body.numbers.get(v).copied(),
                    _ => None,
                })
                && at.is_none()
                && takes(k, &none)
            {
                at = Some(k);
            }
        });
        if let Some(k) = at {
            out = format!("{out} ={k}");
        }
        Ok(out)
    }

    /// The form of the shared function `d` that follows the place it is `handed`: declared here
    /// where its file is read here, its body to come ([`Self::fill_forms`]).  `None` where its file is
    /// built apart and has not made it yet.
    pub(super) fn shared_form(&mut self, d: u32, handed: &[Handed]) -> Option<u32> {
        let ask = self.ask_of(handed);
        let handed = self.handed_of(&ask)?;
        let of = self.data.def(d);
        let mut name = format!("{}@pl", of.name());
        for h in &handed {
            name.push_str(&spelled(h));
        }
        let key = crate::data::made_key(&name, of.made);
        let known = self.data.source_nr(of.source, &key);
        if known != u32::MAX {
            return Some(known);
        }
        if self.data.placed_sources.contains(&of.source) {
            return None;
        }
        let form = self.data.add_ir_twin(
            d,
            crate::twins::Assumption::PlaceFollowed(handed[0].param),
            &name,
            WHY,
        );
        self.data.bodies[form as usize].code = Value::Null;
        self.index_params(form, &whole_place(&handed).levels);
        self.forms.get_mut().unfilled.push_back((d, form, ask));
        Some(form)
    }

    /// Gives each form declared so far its body.
    pub(super) fn fill_forms(&mut self, ops: Ops) {
        while let Some((d, form, ask)) = self.forms.get_mut().unfilled.pop_front() {
            let Some(handed) = self.handed_of(&ask) else {
                continue;
            };
            self.data.refill_ir_twin(
                d,
                form,
                crate::twins::Assumption::PlaceFollowed(handed[0].param),
                WHY,
            );
            self.fill_form(form, &handed, whole_place(&handed), 0, ops);
        }
    }

    /// Declares the forms the program's other files ask of the files this process reads.
    pub(in crate::parser) fn declare_asked_forms(&mut self) {
        let dir = self.headers_dir.clone().filter(|_| self.data.per_file);
        let Some(dir) = dir else {
            return;
        };
        let writes = self.forms.get_mut().writes;
        for (of, ask) in crate::program_asks::given(&dir, &self.data) {
            if ask.writes != writes {
                continue;
            }
            let d = self.data.source_nr(of, &ask.function);
            let mut answer = UNFOLLOWED.to_string();
            if d != u32::MAX && self.form_is_shared(d) {
                self.follow_for(d);
                if let Ok(known) = self.answer(d, &ask.place) {
                    answer = known;
                }
                if moves(&answer)
                    && let Some(handed) = self.handed_of(&ask.place)
                {
                    self.shared_form(d, &handed);
                }
            }
            self.data.asks.answered.insert((of, ask), answer);
        }
    }

    /// In a per-file build: the link forms of each function of a file read here that another
    /// file can call ([`Self::make_link_forms`]), whether a caller asks for them or not.
    pub(crate) fn make_shared_link_forms(&mut self) {
        if !self.data.per_file || !enabled() {
            return;
        }
        let Some(ops) = Ops::of(&self.data) else {
            return;
        };
        for d in 0..self.data.definitions() {
            let def = self.data.def(d);
            let def_body = self.data.body(d);
            if !matches!(def.def_type, DefType::Function)
                || def_body.variables.done
                || matches!(def_body.code.unspan(), Value::Null)
                || def.is_list_form()
                || !def.type_params.is_empty()
                || def.is_made_for_calls()
                || !self.data.callable_elsewhere(d)
            {
                continue;
            }
            self.make_link_forms(d, ops);
        }
    }

    /// The walks are decided: makes the forms they asked for.  What is followed from here on are
    /// the written places.  `false` where a file built apart has still to answer.
    pub(in crate::parser) fn follow_writes_from_here(&mut self) -> bool {
        let Some(ops) = Ops::of(&self.data).filter(|_| self.data.per_file && enabled()) else {
            return true;
        };
        self.fill_forms(ops);
        self.close_asks();
        let forms = self.forms.get_mut();
        forms.writes = true;
        // A body holds now what following its walks made of it.
        forms.known.clear();
        !forms.asked.values().any(|answer| answer == UNANSWERED)
    }

    /// Makes the forms the written places asked for, and keeps what was asked for the headers.
    pub(super) fn finish_forms(&mut self, ops: Ops) {
        if !self.data.per_file {
            return;
        }
        self.fill_forms(ops);
        self.close_asks();
        let asked = std::mem::take(&mut self.forms.get_mut().asked);
        let files = self.files_holding(&asked.keys().map(|k| k.0).collect());
        for ((caller, d, place, writes), answer) in asked {
            let of = self.data.def(d).source;
            let ask = Ask {
                function: self.data.def(d).name().to_string(),
                place,
                writes,
            };
            for &file in files.get(&caller).into_iter().flatten() {
                if file != of {
                    (self.data.asks.asked).insert((file, of, ask.clone()), answer.clone());
                }
            }
        }
    }

    /// The files whose units hold the code of each of `callers`: its own, and for a function made
    /// for the calls that need it each file with such a call.
    fn files_holding(&self, callers: &HashSet<u32>) -> HashMap<u32, HashSet<u16>> {
        let mut out: HashMap<u32, HashSet<u16>> = HashMap::new();
        for &d in callers {
            if !self.data.def(d).is_made_for_calls() {
                out.entry(d).or_default().insert(self.data.def(d).source);
            }
        }
        if callers.len() == out.len() {
            return out;
        }
        let mut work: Vec<(u32, u16)> = (0..self.data.definitions())
            .filter(|&d| !self.data.def(d).is_made_for_calls())
            .map(|d| (d, self.data.def(d).source))
            .collect();
        while let Some((d, file)) = work.pop() {
            self.data.body(d).code.walk(&mut |n| {
                let called = match n {
                    Value::Call(f, _) => *f,
                    Value::FnRef(f, ..) => u32::try_from(*f).unwrap_or(u32::MAX),
                    _ => return,
                };
                if called < self.data.definitions()
                    && self.data.def(called).is_made_for_calls()
                    && out.entry(called).or_default().insert(file)
                {
                    work.push((called, file));
                }
            });
        }
        out
    }
}

/// Does `answer` say that the place moves, in a way a form follows?
fn moves(answer: &str) -> bool {
    ![STAYS, UNFOLLOWED, UNANSWERED]
        .iter()
        .any(|a| answer.starts_with(a))
}

/// The place behind every parameter of `handed`: the one that holds most of it.
fn whole_place(handed: &[Handed]) -> &Follow {
    let most = handed.iter().min_by_key(|h| h.from);
    &most.unwrap_or(&handed[0]).below
}
