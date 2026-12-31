// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker: a function's IR, apart from its definition

//! The IR of the definitions (@PLN253, `function-rows.md` § The structure).
//!
//! A [`Definition`](super::Definition) is what every other function may know of one, and what a
//! header maps.  Its [`Body`] is its own: another function reads it only to optimise.

use super::value::Value;
use crate::variables::Function;
use std::ops::{Index, IndexMut};

/// One definition's IR.
#[derive(Clone)]
pub struct Body {
    /// The code; the parameters are the definition's attributes.  `Value::Null` for a
    /// definition without any.  A constant's value is `Definition::value`.
    pub code: Value,
    /// The variables of the code.
    pub variables: Function,
}

impl Body {
    /// The body of a definition that has no code: `name` and its file, for the variables.
    #[must_use]
    pub fn none(name: &str, file: &str) -> Self {
        Body {
            code: Value::Null,
            variables: Function::new(name, file),
        }
    }

    #[must_use]
    pub fn code(&self) -> &Value {
        &self.code
    }

    #[must_use]
    pub fn variables(&self) -> &Function {
        &self.variables
    }
}

/// The bodies of a [`Data`](super::Data), under the numbers of its definitions.
#[derive(Clone, Default)]
pub struct Bodies {
    held: Vec<Option<Body>>,
}

impl Bodies {
    pub fn push(&mut self, body: Body) {
        self.held.push(Some(body));
    }

    pub fn pop(&mut self) {
        self.held.pop();
    }

    pub fn truncate(&mut self, keep: usize) {
        self.held.truncate(keep);
    }

    /// The body of definition `d`, where there is such a definition and its body is here.
    #[must_use]
    pub fn get(&self, d: usize) -> Option<&Body> {
        self.held.get(d)?.as_ref()
    }

    /// Every body that is here, with its definition's number.
    pub fn iter(&self) -> impl Iterator<Item = (usize, &Body)> {
        self.held
            .iter()
            .enumerate()
            .filter_map(|(d, b)| Some((d, b.as_ref()?)))
    }

    /// [`Self::iter`], to change them.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (usize, &mut Body)> {
        self.held
            .iter_mut()
            .enumerate()
            .filter_map(|(d, b)| Some((d, b.as_mut()?)))
    }
}

impl Index<usize> for Bodies {
    type Output = Body;

    #[track_caller]
    fn index(&self, d: usize) -> &Body {
        self.held[d]
            .as_ref()
            .unwrap_or_else(|| panic!("the body of definition {d} is gone"))
    }
}

impl IndexMut<usize> for Bodies {
    #[track_caller]
    fn index_mut(&mut self, d: usize) -> &mut Body {
        self.held[d]
            .as_mut()
            .unwrap_or_else(|| panic!("the body of definition {d} is gone"))
    }
}
