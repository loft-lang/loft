// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-C-Var` — a type variable a call binds to a variant of a struct enum: it is the variant while
//! everything the call gives agrees on it, and the enum as soon as a function the call gives answers
//! another variant.  A lambda is read with the type its call binds, and what it answers is known when
//! it has been read: the first pass notes the answers, and the second reads the lambda by them.

use super::{Parser, Type};
use crate::data::Data;
use crate::lexer::{LexItem, Position};
use std::collections::HashMap;

/// Where a call's arguments begin: what names the call on both passes.
pub(crate) type CallAt = (&'static str, u32, u32);

/// How an argument begins.
pub(crate) enum Opens {
    /// A short lambda, `|…|`.
    Lambda,
    /// A name, which may be a function declared further down.
    Name(String),
    Other,
}

/// What an argument answers when it is called.
#[derive(Clone)]
enum Given {
    Type(Type),
    /// The function of this name, declared below the call.
    Named(String),
}

/// What the first pass noted of the functions that calls are given.
#[derive(Default)]
pub(crate) struct VariantAnswers {
    /// By lambda: the variant it answers, or the enum where it answers more than one.
    lambdas: HashMap<u32, Type>,
    /// By call: each argument that is a function, under its place or its name.
    calls: HashMap<CallAt, Vec<(usize, String, Given)>>,
    /// The lambda read last.
    pub(crate) last: Option<u32>,
    /// The call whose arguments are being read.
    pub(crate) at: Option<CallAt>,
}

impl Parser {
    pub(crate) fn call_at(at: &Position) -> CallAt {
        (at.file.as_str(), at.line, at.pos)
    }

    /// Pass 1 — the function being read answers a value of type `t`.
    pub(crate) fn note_lambda_answer(&mut self, t: &Type) {
        if !self.first_pass
            || self.context == u32::MAX
            || !self
                .data
                .def(self.context)
                .label()
                .starts_with("n___lambda_")
        {
            return;
        }
        let t = t.peel_link().unrewritten().base().without_deps();
        let whole = Self::whole_element(&self.data, t.clone());
        if !matches!(whole.base(), Type::Enum(_, true, _)) {
            return;
        }
        let answers = &mut self.variant_answers.lambdas;
        let noted = answers.entry(self.context).or_insert_with(|| t.clone());
        if *noted != t {
            *noted = whole;
        }
    }

    /// Pass 1 — the lambda `d` has been read.  One that its call reads as answering a variant, and
    /// that answers another, is published as answering the enum.
    pub(crate) fn settle_lambda_answer(&mut self, d: u32) {
        if !self.first_pass {
            return;
        }
        self.variant_answers.last = Some(d);
        let read = self.data.def(d).returned().without_deps();
        if let Some(answer) = self.variant_answers.lambdas.get(&d)
            && Self::answers_another(&self.data, &read, answer)
        {
            self.data.definitions[d as usize].returned = Self::whole_element(&self.data, read);
        }
    }

    /// Is `bound` a variant, and `answer` the enum it is of or another variant of that?
    fn answers_another(data: &Data, bound: &Type, answer: &Type) -> bool {
        let answer = answer.unrewritten().without_deps();
        Self::enum_of_variant(data, bound).is_some_and(|whole| {
            answer != bound.without_deps() && Self::whole_element(data, answer) == whole
        })
    }

    /// How the argument that comes next begins.
    pub(crate) fn argument_opens(&mut self) -> Opens {
        self.variant_answers.last = None;
        if !self.first_pass {
            return Opens::Other;
        }
        if self.lexer.peek_token("|") || self.lexer.peek_token("||") {
            return Opens::Lambda;
        }
        match &self.lexer.peek().has {
            LexItem::Identifier(name) => Opens::Name(name.clone()),
            _ => Opens::Other,
        }
    }

    /// Pass 1 — the argument at `place`, or named `name`, of the call at `at` began as `opens` and is
    /// of type `t`.
    pub(crate) fn note_given(
        &mut self,
        at: CallAt,
        place: usize,
        name: &str,
        opens: Opens,
        t: &Type,
    ) {
        if !self.first_pass {
            return;
        }
        let given = match (opens, t.peel_link().base()) {
            (Opens::Lambda, _) => {
                let Some(answer) = self
                    .variant_answers
                    .last
                    .and_then(|d| self.variant_answers.lambdas.get(&d))
                else {
                    return;
                };
                Given::Type(answer.clone())
            }
            (_, Type::Function(_, ret, ..)) => Given::Type(ret.without_deps()),
            (Opens::Name(function), Type::Unknown(_)) => Given::Named(function),
            _ => return,
        };
        self.variant_answers
            .calls
            .entry(at)
            .or_default()
            .push((place, name.to_string(), given));
    }

    /// What the call being read is given for its parameter `place`, called `name`, answers, as pass 1
    /// noted it.
    fn given_answer(&self, place: usize, name: &str) -> Option<Type> {
        let given = self.variant_answers.calls.get(&self.variant_answers.at?)?;
        let (.., answer) = given
            .iter()
            .find(|(p, n, _)| if n.is_empty() { *p == place } else { n == name })?;
        match answer {
            Given::Type(t) => Some(t.clone()),
            Given::Named(function) => {
                let d = self.written_def(&format!("n_{function}"));
                (d != u32::MAX).then(|| self.data.def(d).returned().without_deps())
            }
        }
    }

    /// The type the variable `v` of the template `g` is bound to, where the arguments read so far bind
    /// it to `bound`: the enum of that variant if a function the call gives answers another one.
    pub(crate) fn bound_by_answers(&self, g: u32, v: u32, bound: Type) -> Type {
        if self.first_pass || Self::enum_of_variant(&self.data, &bound).is_none() {
            return bound;
        }
        let params = self.data.def(g).attributes();
        let another = params.iter().enumerate().any(|(i, p)| {
            self.given_answer(i, &p.name)
                .is_some_and(|got| Self::gives_another(&self.data, &p.typedef, v, &bound, &got))
        });
        if another {
            Self::whole_element(&self.data, bound)
        } else {
            bound
        }
    }

    /// The accumulator of a fold over `bound`, whose function is the argument at `place`.
    pub(crate) fn fold_by_answers(&self, place: usize, bound: Type) -> Type {
        if !self.first_pass
            && let Some(got) = self.given_answer(place, "")
            && Self::answers_another(&self.data, &bound, &got)
        {
            return Self::whole_element(&self.data, bound);
        }
        bound
    }

    /// Does the parameter `declared`, a function that answers the variable `v`, make another type of it
    /// than the variant `bound` where the function given answers `got`?
    fn gives_another(data: &Data, declared: &Type, v: u32, bound: &Type, got: &Type) -> bool {
        let Type::Function(_, ret, ..) = declared.peel_link().base() else {
            return false;
        };
        data.type_mentions(ret, v)
            && Self::answers_another(data, bound, &Self::resolve_type_var(data, ret, v, got))
    }

    /// [`Self::gives_another`] for an argument whose type is known.
    pub(super) fn argument_gives_another(
        data: &Data,
        declared: &Type,
        v: u32,
        bound: &Type,
        argument: &Type,
    ) -> bool {
        matches!(argument.peel_link().base(), Type::Function(_, got, ..)
            if Self::gives_another(data, declared, v, bound, got))
    }

    /// Pass 2 — the parameter `v` of the lambda being read, which has `written` of them and which pass 1
    /// read as a variant, is of the enum `t` where what the call gives does not agree on that variant.
    /// So is a local bound to it, one that became the buffer of the answer included.
    pub(crate) fn widen_lambda_parameter(&mut self, v: u16, t: &Type, written: usize) {
        let read = self.vars.tp(v).without_deps();
        if Self::enum_of_variant(&self.data, &read).is_none_or(|whole| whole != *t) {
            return;
        }
        for local in 0..self.vars.count() {
            if (local == v || local as usize >= written)
                && self.vars.tp(local).without_deps() == read
            {
                let mut whole = t.clone();
                for d in self.vars.tp(local).depend() {
                    whole = whole.depending(d);
                }
                self.vars.set_type(local, whole);
            }
        }
        let hidden = &mut self.data.definitions[self.context as usize].attributes;
        for a in hidden.iter_mut().skip(written) {
            if a.typedef.without_deps() == read {
                a.typedef = t.clone();
            }
        }
    }

    /// Does a function read as answering the variant `result` end in a value of its enum?
    pub(crate) fn answers_beside(&self, t: &Type, result: &Type) -> bool {
        Self::answers_another(&self.data, result, t)
    }
}
