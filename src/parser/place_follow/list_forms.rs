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
    DefType, Effect, FOLLOWED_ELSEWHERE, Follow, Given, Handed, HashSet, I32, Kinds, Level,
    NOT_ANSWERED, OTHER_FILE, Ops, Parser, PlaceStep, REACHES_NOTHING, Seen, Stopped, Type, Value,
    WHY, called_slot, enabled, report, spelled, written_params,
};
use crate::data::Ask;
use crate::program_asks::UNANSWERED;
use crate::scopes::{FACT_WALK_EFFECTS, placed_fact};
use crate::variables::Function;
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
    /// The function whose own writes are followed now; none while a form is made.
    pub(super) writer: Option<u32>,
    /// A function whose body is here is read through its body, its answer left aside
    /// ([`Parser::goes_round`]).
    pub(super) through: bool,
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
            // A closure is followed where it is made.
            && self.closure_param(d).is_none()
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
        // Only a per-file build works them out.
        (self.data.per_file).then(|| self.data.walk_effects.get(&of).map_or("", String::as_str))
    }

    /// The place below the parameters `handed`, as an ask spells it: for each parameter its
    /// number, the steps, how each element is found (`i`, or its keys) and how many of the
    /// place's elements lie before it.  Behind them each function it was handed and calls
    /// (`f<parameter>=<name>`, `-` for one that moves no list).
    fn ask_of(&self, d: u32, functions: &[Option<u32>], handed: &[Handed]) -> String {
        let first = handed.iter().map(|h| h.from).min().unwrap_or(0);
        let one = |h: &Handed| {
            let levels: Vec<String> = (h.below.levels.iter())
                .map(|l| {
                    if l.index.is_some() {
                        return "i".to_string();
                    }
                    let mut types = None;
                    let key = |(n, k)| {
                        self.key_text(k).unwrap_or_else(|| {
                            let types = types.get_or_insert_with(|| match l.types.as_slice() {
                                [] => self.key_types(l.row),
                                known => known.to_vec(),
                            });
                            types.get(n).map_or("x".to_string(), |tp| self.open_key(tp))
                        })
                    };
                    let keys: Vec<String> = l.keys.iter().enumerate().map(key).collect();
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
        let mut all: Vec<String> = handed.iter().map(one).collect();
        let source = self.data.def(d).source;
        for k in self
            .moves_fact(d)
            .unwrap_or_default()
            .split(' ')
            .filter_map(called_slot)
        {
            let Some(f) = functions.get(k).copied().flatten() else {
                continue;
            };
            if self.is_quiet(f) {
                all.push(format!("f{k}=-"));
            } else if self.data.def(f).source == source && self.closure_param(f).is_none() {
                all.push(format!("f{k}={}", self.data.def(f).name()));
            }
        }
        all.join(" ")
    }

    /// The functions `ask` says that `d` is handed, by parameter.
    fn functions_of_ask(&self, d: u32, ask: &str) -> Vec<Option<u32>> {
        let def = self.data.def(d);
        let mut out = vec![None; def.attributes().len()];
        for one in ask.split(' ') {
            let Some((k, name)) = one.strip_prefix('f').and_then(|f| f.split_once('=')) else {
                continue;
            };
            let f = if name == "-" {
                REACHES_NOTHING
            } else {
                match self.data.source_nr(def.source, name) {
                    u32::MAX => continue,
                    f => f,
                }
            };
            if let Some(at) = k.parse().ok().and_then(|k: usize| out.get_mut(k)) {
                *at = Some(f);
            }
        }
        out
    }

    /// A key as an ask spells it, its kind first; `None` where its value is not known here.
    fn key_text(&self, key: &Value) -> Option<String> {
        Some(match key.unspan() {
            Value::Int(k) => format!("i{k}"),
            Value::Long(k) => format!("l{k}"),
            Value::Enum(k, tp) => {
                let of = self.database.types.get(usize::from(*tp))?;
                format!("e{k}.{}", hex(&of.name))
            }
            Value::Boolean(b) => format!("b{}", u8::from(*b)),
            Value::Text(t) => format!("t{}", hex(t)),
            _ => return None,
        })
    }

    /// A key whose value is not known, by the type it arrives in.
    fn open_key(&self, tp: &Type) -> String {
        match tp.base() {
            Type::Integer(_) => "xi".to_string(),
            Type::Text(_) => "xt".to_string(),
            Type::Float => "xf".to_string(),
            Type::Single => "xs".to_string(),
            Type::Boolean => "xb".to_string(),
            Type::Character => "xc".to_string(),
            Type::Enum(d, ..) => format!("xe{}", hex(self.data.def(*d).name())),
            _ => "x".to_string(),
        }
    }

    /// [`Self::open_key`] read back for a key of `d`; `None` where that type is not known here.
    fn open_key_type(&self, d: u32, text: &str) -> Option<Type> {
        Some(match text {
            "xi" => Type::Integer(crate::data::IntegerSpec::wide()),
            "xt" => Type::Text(crate::data::Deps::none()),
            "xf" => Type::Float,
            "xs" => Type::Single,
            "xb" => Type::Boolean,
            "xc" => Type::Character,
            _ => {
                let name = unhex(text.strip_prefix("xe")?)?;
                let found = (0..self.data.definitions()).filter(|&e| {
                    matches!(self.data.def(e).def_type, DefType::Enum)
                        && self.data.def(e).name() == name
                });
                // Of two enums of one name, the one the function's own file names.
                let own = self.data.source_nr(self.data.def(d).source, &name);
                let found: Vec<u32> = found.collect();
                let e = match found.as_slice() {
                    [e] => *e,
                    _ => *found.iter().find(|&&e| e == own)?,
                };
                self.data.def(e).returned.clone()
            }
        })
    }

    /// [`Self::key_text`] read back; `None` for a key whose value is not known.
    fn key_of(&self, text: &str) -> Option<Value> {
        let (kind, rest) = text.split_at_checked(1).unwrap_or(("x", ""));
        match kind {
            "i" => rest.parse().ok().map(Value::Int),
            "l" => rest.parse().ok().map(Value::Long),
            "e" => rest.split_once('.').and_then(|(k, of)| {
                let tp = self.database.name(&unhex(of)?);
                (tp != u16::MAX).then_some(Value::Enum(k.parse().ok()?, tp))
            }),
            "b" => Some(Value::Boolean(rest == "1")),
            "t" => unhex(rest).map(Value::Text),
            _ => None,
        }
    }

    /// [`Self::ask_of`] read back; `None` where a part of it is not known here.
    fn handed_of(&self, d: u32, ask: &str) -> Option<Vec<Handed>> {
        ask.split(' ')
            .filter(|one| !one.starts_with('f'))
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
                            let (mut keys, mut types) = (Vec::new(), Vec::new());
                            let texts = how.strip_prefix('k').unwrap_or_default().split(',');
                            for (n, text) in texts.filter(|k| !k.is_empty()).enumerate() {
                                let key = self.key_of(text);
                                types.push(match &key {
                                    // A key its name spells arrives in no parameter.
                                    Some(_) => I32.clone(),
                                    None => self.open_key_type(d, text)?,
                                });
                                let n = u16::try_from(n).ok()?;
                                keys.push(key.unwrap_or(Value::Var(OPEN_KEY - 50 * index - n)));
                            }
                            levels.push(Level {
                                pos,
                                index: (how == "i").then_some(u16::MAX - 1 - index),
                                keys,
                                row: u16::MAX,
                                types,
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
        given: &Given,
        handed: &[Handed],
    ) -> Result<Effect, Stopped> {
        let def = self.data.def(d);
        if given.numbers.len() != def.attributes().len() {
            return Err("a function called with other parameters than it has");
        }
        let answer = self.answer(d, &self.ask_of(d, &given.functions, handed))?;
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
            Some(("@", p)) => {
                (p.parse().ok()).and_then(|p: usize| given.numbers.get(p).copied()?)
            }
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
            by_handed: has('h'),
            shifts: if has('2') { 2 } else { 1 },
            kinds: Kinds {
                insert: has('i'),
                remove: has('r'),
                reverse: has('v'),
                sort: has('s'),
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
    /// element may be gone, `h` where a function it was handed makes a move, `2` for more than one
    /// move, and behind it which element is removed:
    /// `=<position>`, or `@<parameter>` that gives it.
    fn answer_of_body(&self, d: u32, ask: &str) -> Result<String, Stopped> {
        // A form moves what its function moves; its own body may not be there yet.
        let of = self.plain_of(d);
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
        let Some(mut handed) = self.handed_of(d, ask) else {
            return Ok(UNFOLLOWED.to_string());
        };
        let mut none = Given::nothing(self.data.def(d).attributes().len());
        none.functions = self.functions_of_ask(d, ask);
        let effect =
            |given: &Given, handed: &[Handed]| self.body_effect(d, given, handed, &mut Seen::new());
        let e = match effect(&none, &handed) {
            Ok(e) => e,
            Err(OTHER_FILE) => return Err(OTHER_FILE),
            Err(NOT_ANSWERED) => return Ok(UNANSWERED.to_string()),
            Err(why) => {
                if report() {
                    let name = self.data.def(d).name();
                    eprintln!("[place follow] {name} does not follow `{ask}`: {why}");
                }
                return Ok(UNFOLLOWED.to_string());
            }
        };
        let Kinds {
            insert,
            remove,
            reverse,
            sort,
            renew,
            again,
        } = e.kinds;
        let mut out: String = [
            (!e.moves, '-'),
            (insert, 'i'),
            (remove, 'r'),
            (reverse, 'v'),
            (sort, 's'),
            (renew, 'w'),
            (again, 'a'),
            (e.ends, 'e'),
            (e.by_handed, 'h'),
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
        let mut takes = |at: i32, given: &Given| {
            handed[0].below.levels[0].written = Some(at);
            effect(given, &handed).is_ok_and(|e| e.takes)
        };
        // A number no program is likely to write stands for the argument.
        for p in 0..written_params(self.data.def(d)) {
            let mut given = none.clone();
            given.numbers[p] = Some(i32::MAX - 1);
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
    pub(super) fn shared_form(
        &mut self,
        d: u32,
        handed: &[Handed],
        functions: &[Option<u32>],
    ) -> Option<u32> {
        let ask = self.ask_of(d, functions, handed);
        self.asked_form(d, &ask)
    }

    /// `@FR-I-Index` — would the form of the form `d` lead to a form of that one, and so on?  A
    /// function that calls itself inside its own walk hands on the walk's position; each level
    /// has one more, and a form has a fixed number.  Such a call keeps the positions it has: the
    /// place followed here stays where it was, as in a form read with its caller (loft#3724).
    pub(super) fn nests_without_end(
        &self,
        d: u32,
        vars: &crate::variables::Function,
        call: &Value,
    ) -> bool {
        let (caller, writes) = {
            let forms = self.forms.borrow();
            (forms.caller, forms.writes)
        };
        if writes {
            return false;
        }
        let is_form = |f: u32| self.data.def(f).is_list_form();
        let Value::Call(_, args) = call.unspan() else {
            return false;
        };
        let own = |a: &Value| match a.unspan() {
            Value::Call(op, of) if self.op_name(*op) == "OpCreateStack" => {
                matches!(of[0].unspan(), Value::Var(v) if !vars.is_argument(*v))
            }
            _ => false,
        };
        let plain = self.plain_of(d);
        is_form(d)
            && is_form(caller)
            && args[written_params(self.data.def(plain))..written_params(self.data.def(d))]
                .iter()
                .any(own)
            && self.calls_on_to(plain, self.plain_of(caller))
    }

    /// Would the form `d` need a form of its own for a write of the function it comes back to?  A
    /// write in a form follows its element through one more form of each function its value calls;
    /// where such a call comes back to the function the write stands in, every form asks for a
    /// next one.  A write of a place `d` follows already gets none; a program has so many places,
    /// so there is a last form.  `seen`: what a call of `d` runs, as far as its bodies were read.
    pub(super) fn goes_round(
        &self,
        d: u32,
        given: &Given,
        handed: &[Handed],
        mut seen: Seen,
    ) -> bool {
        let writer = self.forms.borrow().writer;
        let Some(writer) = writer.filter(|_| self.follows_already(d, handed)) else {
            return false;
        };
        if self.form_is_shared(d) {
            self.forms.borrow_mut().through = true;
            // Where it stops does not matter: what it came by is in `seen`.
            let _ = self.body_effect(self.plain_of(d), given, handed, &mut seen);
            self.forms.borrow_mut().through = false;
        }
        let writer = self.plain_of(writer);
        seen.iter().any(|(f, _)| self.plain_of(*f) == writer)
    }

    /// Is `d` a form that follows the place it is `handed`?
    fn follows_already(&self, d: u32, handed: &[Handed]) -> bool {
        let place: String = handed.iter().map(spelled).collect();
        let name = self.data.def(d).name();
        name.split('@').skip(1).any(|form| {
            (form.strip_prefix("pf").or(form.strip_prefix("pl")))
                .and_then(|f| f.strip_prefix(place.as_str()))
                .is_some_and(|rest| rest.is_empty() || rest.starts_with("_g"))
        })
    }

    /// Is `d` read through its body now, whatever it answers?
    pub(super) fn read_through(&self, d: u32) -> bool {
        self.forms.borrow().through && !matches!(self.data.body(d).code.unspan(), Value::Null)
    }

    /// Is `d` a followed form, a shared one or one of its own file (`<name>@pf…`)?
    fn is_followed_form(&self, d: u32) -> bool {
        let def = self.data.def(d);
        def.is_list_form() || def.name().contains("@pf")
    }

    /// The function the form `d` was made of; `d` itself for any other.
    fn plain_of(&self, d: u32) -> u32 {
        let mut of = d;
        while self.is_followed_form(of) {
            let origin = self.data.twins.origin_of(of);
            if origin == of {
                // A form of a file built apart.
                let def = self.data.def(of);
                let plain = def.name().split("@pl_").next().unwrap_or_default();
                let key = crate::data::made_key(plain, def.made);
                let found = self.data.source_nr(def.source, &key);
                return if found == u32::MAX { of } else { found };
            }
            of = origin;
        }
        of
    }

    /// Does a call in `from`, or in a function it calls, call `to`?  A form counts as its function.
    fn calls_on_to(&self, from: u32, to: u32) -> bool {
        let mut seen = HashSet::from([from]);
        let mut work = vec![from];
        let mut found = false;
        while let Some(f) = work.pop() {
            self.data.body(f).code.walk(&mut |n| {
                if let Value::Call(c, _) = n {
                    let c = self.plain_of(*c);
                    found |= c == to;
                    if seen.insert(c) {
                        work.push(c);
                    }
                }
            });
            if found {
                return true;
            }
        }
        false
    }

    /// [`Self::shared_form`] of the place `ask` spells.
    fn asked_form(&mut self, d: u32, ask: &str) -> Option<u32> {
        let handed = self.handed_of(d, ask)?;
        let answer = self.answer(d, ask).ok()?;
        let kinds = answer.split(' ').next().unwrap_or_default();
        let of = self.data.def(d);
        let mut name = format!("{}@pl", of.name());
        for h in &handed {
            name.push_str(&spelled(h));
        }
        if kinds.contains('h') {
            for f in ask.split(' ').filter(|f| f.starts_with('f')) {
                let (k, of) = f[1..].split_once('=')?;
                name = format!("{name}_g{k}_{}", if of == "-" { "any" } else { of });
            }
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
        self.place_params(form, &whole_place(&handed).levels);
        let unfilled = (d, form, ask.to_string());
        self.forms.get_mut().unfilled.push_back(unfilled);
        Some(form)
    }

    /// Gives each form declared so far its body.
    pub(super) fn fill_forms(&mut self, ops: Ops) {
        while let Some((d, form, ask)) = self.forms.get_mut().unfilled.pop_front() {
            let Some(handed) = self.handed_of(d, &ask) else {
                continue;
            };
            self.data.refill_ir_twin(
                d,
                form,
                crate::twins::Assumption::PlaceFollowed(handed[0].param),
                WHY,
            );
            let functions = self.functions_of_ask(d, &ask);
            let place = whole_place(&handed);
            self.fill_form(form, &handed, place, (0, &functions), ops);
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
                if moves(&answer) {
                    self.asked_form(d, &ask.place);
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

    /// What is followed from here on are the walks: of the standard library first, then of the
    /// program, whose written places come after both.
    pub(in crate::parser) fn follow_walks_from_here(&mut self) {
        let forms = self.forms.get_mut();
        forms.writes = false;
        forms.known.clear();
    }

    /// The walks are decided: makes the forms they asked for.  What is followed from here on are
    /// the written places.  `false` where a file built apart has still to answer.
    pub(in crate::parser) fn follow_writes_from_here(&mut self) -> bool {
        let Some(ops) = Ops::of(&self.data).filter(|_| self.data.per_file && enabled()) else {
            self.forms.get_mut().writes = true;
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

    /// Keeps what was asked for the headers; `followed` holds the bodies whose writes were
    /// followed, which stand in the program from here on.
    pub(super) fn finish_forms(&mut self, followed: Vec<(u32, Function, Value)>) {
        if self.data.per_file {
            self.close_asks();
        }
        for (d, vars, code) in followed {
            let def_body = &mut self.data.bodies[d as usize];
            def_body.variables = vars;
            def_body.code = code;
        }
        if !self.data.per_file {
            return;
        }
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

/// The variable that stands for the first open key of a place's first element.
pub(super) const OPEN_KEY: u16 = u16::MAX - 1000;

/// `name` in characters an ask may hold.
fn hex(name: &str) -> String {
    let parts: Vec<String> = name.bytes().map(|b| format!("{b:02x}")).collect();
    parts.concat()
}

fn unhex(text: &str) -> Option<String> {
    let bytes: Option<Vec<u8>> = (0..text.len() / 2)
        .map(|i| u8::from_str_radix(text.get(2 * i..2 * i + 2)?, 16).ok())
        .collect();
    String::from_utf8(bytes?).ok()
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
