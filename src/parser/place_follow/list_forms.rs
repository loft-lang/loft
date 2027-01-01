// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @I58 — `@FR-E-Place`, `@FR-F-Order` — the followed form of a function another file calls
//! (`<name>@pl_<parameter>f<offset>…i`).  It is a fact of the function alone: which lists that
//! lie in plain fields of a parameter its body moves.  So the file that holds the function makes
//! one form for each, asked for or not, and its header holds the form as a function of the file.
//! A caller finds it by its name, and no body is read again.
//!
//! The form takes the index of the element of that one list.  A function that moves a list in
//! an element, one behind a key, or two lists of one place, has no such form: a caller in another
//! file is then built with the file it calls ([`super::OTHER_FILE`]).

use super::{
    Body, DefType, Effect, Follow, Given, Handed, HashSet, Kinds, Level, Ops, Parser, PlaceStep,
    Stopped, Value, enabled, spelled, written_params,
};
use crate::scopes::{FACT_LIST_FORM, FACT_WALK_EFFECTS, placed_fact};

/// The first list `h` names, where it lies in plain fields of the parameter.
fn first_list(h: &Handed) -> Option<Handed> {
    let level = h.below.levels.first()?;
    level.index?;
    let steps = &h.below.steps;
    let plain = |s: &PlaceStep| matches!(s, PlaceStep::Field { .. });
    steps[..level.pos].iter().all(plain).then(|| Handed {
        param: h.param,
        below: Follow {
            root: h.below.root,
            steps: steps[..=level.pos].to_vec(),
            levels: vec![level.clone()],
        },
        from: 0,
        conds: h.conds.clone(),
    })
}

impl Parser {
    /// The name of the form of `d` that follows an element of `list`.
    pub(super) fn list_form_name(&self, d: u32, list: &Handed) -> String {
        format!("{}@pl{}", self.data.def(d).name(), spelled(list))
    }

    /// The list whose form of `d` serves a caller that reaches its place through `handed`: the
    /// one list on the way that `d` moves.
    pub(super) fn list_form_serves(&self, d: u32, handed: &[Handed]) -> Option<Handed> {
        let [h] = handed else {
            return None;
        };
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        let list = first_list(h).filter(|l| usize::from(l.param) < written_params(def))?;
        if matches!(def_body.code.unspan(), Value::Null) {
            return (self.placed_list_form(d, &list).is_some()
                && self.moves_no_other_list(d, h, &list))
            .then_some(list);
        }
        let none = Given::nothing(def.attributes().len());
        let of = |h: &Handed| {
            let below = Handed {
                conds: Vec::new(),
                below: h.below.clone(),
                ..*h
            };
            self.callee_effect(d, &none, &[below], &mut HashSet::new())
                .ok()
        };
        let one = of(&list).filter(|e| e.moves)?;
        (of(h) == Some(one)).then_some(list)
    }

    /// The form of `d`, placed from its header, that follows an element of `list`.
    fn placed_list_form(&self, d: u32, list: &Handed) -> Option<u32> {
        let def = self.data.def(d);
        let name = self.list_form_name(d, list);
        let key = crate::data::made_key(&name, def.made);
        let form = self.data.source_nr(def.source, &key);
        (form != u32::MAX).then_some(form)
    }

    /// Does `d`, placed from its header, move nothing on the way to the place of `h` but `list`?
    fn moves_no_other_list(&self, d: u32, h: &Handed, list: &Handed) -> bool {
        let Some(fact) = placed_fact(&self.data, d, FACT_WALK_EFFECTS) else {
            return false;
        };
        fact.iter()
            .flat_map(|t| t.split(' '))
            .filter(|token| self.effect_meets(token, h))
            .all(|token| {
                let steps = self.steps_of(token.split_once('=').map_or("", |(_, s)| s));
                steps.len() + 1 == list.below.steps.len() && !steps.contains(&PlaceStep::Deeper)
            })
    }

    /// What `d`, placed from its header, does to the element `handed` names, as the fact of its
    /// form says.
    pub(super) fn placed_effect(
        &self,
        d: u32,
        numbers: &[Option<i32>],
        handed: &[Handed],
    ) -> Result<Effect, Stopped> {
        let fact = self.list_form_serves(d, handed).and_then(|list| {
            let form = self.placed_list_form(d, &list)?;
            Some((placed_fact(&self.data, form, FACT_LIST_FORM)??, list))
        });
        let Some((fact, list)) = fact else {
            return Err(super::OTHER_FILE);
        };
        let (kinds, at) = fact.split_once(' ').unwrap_or((fact, ""));
        let written = list.below.levels[0].written;
        let at = match at.split_at_checked(1) {
            Some(("=", k)) => k.parse().ok(),
            Some(("@", p)) => (p.parse().ok()).and_then(|p: usize| numbers.get(p).copied()?),
            _ => None,
        };
        let has = |c: char| kinds.contains(c);
        Ok(Effect {
            moves: true,
            ends: has('e'),
            takes: at.is_some() && at == written,
            by_handed: false,
            shifts: if has('2') { 2 } else { 1 },
            kinds: Kinds {
                insert: has('i'),
                remove: has('r'),
                reverse: has('v'),
                sort: has('s'),
                renew: has('w'),
                again: has('a'),
            },
        })
    }

    /// The fact a header gives of a form: a letter for each kind of move (`Kinds`), `e` where the
    /// element may be gone, `2` for more than one move, and behind it which element is removed:
    /// `=<position>`, or `@<parameter>` that gives it.
    fn list_form_fact(&self, d: u32, list: &Handed, e: Effect, body: &Body) -> String {
        let Kinds {
            insert,
            remove,
            reverse,
            sort,
            renew,
            again,
        } = e.kinds;
        let mut out: String = [
            (insert, 'i'),
            (remove, 'r'),
            (reverse, 'v'),
            (sort, 's'),
            (renew, 'w'),
            (again, 'a'),
            (e.ends, 'e'),
            (e.shifts > 1, '2'),
        ]
        .into_iter()
        .filter_map(|(on, c)| on.then_some(c))
        .collect();
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        let none = Given::nothing(def.attributes().len());
        let takes = |at: i32, given: &Given| {
            let mut h = Handed {
                below: list.below.clone(),
                conds: Vec::new(),
                ..*list
            };
            h.below.levels[0].written = Some(at);
            self.callee_effect(d, given, &[h], &mut HashSet::new())
                .is_ok_and(|e| e.takes)
        };
        let mut at = String::new();
        // A number no program is likely to write stands for the argument.
        for p in 0..written_params(def) {
            let mut given = none.clone();
            given.numbers[p] = Some(i32::MAX - 1);
            if at.is_empty() && takes(i32::MAX - 1, &given) {
                at = format!(" @{p}");
            }
        }
        def_body.code.walk(&mut |n| {
            if let Value::Call(op, args) = n
                && self.op_name(*op) == "OpRemoveVector"
                && let Some(k) = args.get(2).and_then(|k| match k.unspan() {
                    Value::Int(k) => Some(*k),
                    Value::Var(v) => body.numbers.get(v).copied(),
                    _ => None,
                })
                && at.is_empty()
                && takes(k, &none)
            {
                at = format!(" ={k}");
            }
        });
        out.push_str(&at);
        out
    }

    /// The lists in plain fields of a parameter that the body of `d` moves itself.
    fn own_moved_lists(&self, d: u32, body: &Body) -> Vec<Handed> {
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        let first = written_params(def);
        let mut out: Vec<Handed> = Vec::new();
        def_body.code.walk(&mut |n| {
            let Value::Call(op, args) = n else { return };
            if !matches!(
                self.op_name(*op),
                "OpInsertVector" | "OpRemoveVector" | "OpReverseVector" | "OpSortVector"
            ) && !super::sorts::is_sort(&self.data, *op)
            {
                return;
            }
            let place = (args.first())
                .and_then(|list| self.replace_place_in(&def_body.variables, list))
                .and_then(|p| Self::past_names(&p, body))
                .map(|(p, _)| p);
            let Some(place) = place else { return };
            let plain = |s: &PlaceStep| matches!(s, PlaceStep::Field { .. });
            if usize::from(place.root) >= first || !place.steps.iter().all(plain) {
                return;
            }
            let pos = place.steps.len();
            let mut steps = place.steps.clone();
            steps.push(PlaceStep::Element);
            let list = Handed {
                param: place.root,
                below: Follow {
                    root: place.root,
                    steps,
                    levels: vec![Level {
                        pos,
                        index: Some(u16::MAX - 1),
                        keys: Vec::new(),
                        row: u16::MAX,
                        written: None,
                    }],
                },
                from: 0,
                conds: Vec::new(),
            };
            if !out.iter().any(|o| spelled(o) == spelled(&list)) {
                out.push(list);
            }
        });
        out
    }

    /// In a per-file build: the forms (and [`Self::make_link_forms`]) of each function of a file read here that another file can
    /// call, whether a caller asks for them or not.
    pub(crate) fn make_list_forms(&mut self) {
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
                || !def.type_params.is_empty()
                || def.is_made_for_calls()
                || !self.data.callable_elsewhere(d)
            {
                continue;
            }
            let body = self.body_facts(&def_body.variables, &def_body.code);
            let none = Given::nothing(def.attributes().len());
            self.make_link_forms(d, ops);
            for list in self.own_moved_lists(d, &body) {
                let of = std::slice::from_ref(&list);
                let Ok(e) = self.callee_effect(d, &none, of, &mut HashSet::new()) else {
                    continue;
                };
                let fact = self.list_form_fact(d, &list, e, &body);
                let form = self.list_form(d, &list, ops);
                self.data.list_forms.insert(form, fact);
            }
        }
    }

    /// The form of `d` that follows an element of `list`, made where it is not there yet.
    pub(super) fn list_form(&mut self, d: u32, list: &Handed, ops: Ops) -> u32 {
        let name = self.list_form_name(d, list);
        self.form_named(
            d,
            &name,
            std::slice::from_ref(list),
            &list.below,
            (0, &[]),
            ops,
        )
    }
}
