// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-C-Var` — where a struct enum's variant is a type.  A parameter may ask for one variant; a
//! variable, a field, an answer and an element of a collection are of the enum.

use super::{Level, Parser, diagnostic_format};
use crate::data::{Data, DefType, Type};
use crate::lexer::Position;

/// What a written type is for.
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum TypePlace {
    /// A place of its own: a variant there is refused.
    #[default]
    Whole,
    /// A parameter, or an expression that asks about a type: a variant is one there.
    Variant,
    /// The element of this kind of keyed collection.
    Keyed(&'static str),
    /// What a `type` declaration names: an alias of a variant is one, and is judged where it is used.
    Alias,
}

/// A variant's name, or a name nothing had declared yet, written as a type.
pub(crate) struct VariantMention {
    def: u32,
    at: Position,
    keyed: Option<&'static str>,
    alias: bool,
}

impl Parser {
    /// The kind of keyed collection `name` spells.
    pub(crate) fn type_place_in(name: &str) -> TypePlace {
        ["hash", "sorted", "index", "trie", "spatial"]
            .into_iter()
            .find(|k| *k == name)
            .map_or(TypePlace::Whole, TypePlace::Keyed)
    }

    /// A variant written in `place` is noted for [`Self::refuse_variant_mentions`] and read on
    /// as its enum.  The element of a keyed collection stays the variant, whose fields its key
    /// names.
    pub(crate) fn whole_enum(
        &mut self,
        name: &str,
        at: Position,
        place: TypePlace,
        t: Type,
    ) -> Type {
        let keyed = match place {
            TypePlace::Variant => return t,
            TypePlace::Whole | TypePlace::Alias => None,
            TypePlace::Keyed(kind) => Some(kind),
        };
        let (Type::Reference(def, _) | Type::Unknown(def)) = t.base() else {
            return t;
        };
        let def = *def;
        if name == "reference"
            || def == 0
            || !matches!(
                self.data.def_type(def),
                DefType::EnumValue | DefType::Unknown | DefType::Type
            )
        {
            return t;
        }
        if self.first_pass {
            let alias = place == TypePlace::Alias;
            self.variant_mentions.push(VariantMention {
                def,
                at,
                keyed,
                alias,
            });
        }
        if place == TypePlace::Alias {
            return t;
        }
        let parent = self.data.def(def).parent();
        if keyed.is_some() {
            return t;
        }
        if self.plain_enum(parent) {
            let whole = self.data.def(parent).returned().clone();
            return if matches!(t, Type::Optional(_)) {
                Type::optional(whole)
            } else {
                whole
            };
        }
        Self::whole_element(&self.data, t)
    }

    /// The type a list, a field or a generic struct holds a value of type `t` as: a variant's is
    /// its enum, absent where `t` may be.
    pub(crate) fn whole_element(data: &Data, t: Type) -> Type {
        match Self::enum_of_variant(data, &t) {
            Some(whole) if matches!(t, Type::Optional(_)) => Type::optional(whole),
            Some(whole) => whole,
            None => t,
        }
    }

    /// Does `tp` hold the type variable `v` inside another type — a list's element, an argument
    /// of a generic struct — rather than being it?
    pub(super) fn holds_type_var(data: &Data, tp: &Type, v: u32) -> bool {
        match tp {
            Type::Optional(t) | Type::RefVar(t) | Type::Rewritten(t) => {
                Self::holds_type_var(data, t, v)
            }
            Type::Tuple(ts) => ts.iter().any(|t| Self::holds_type_var(data, t, v)),
            Type::Reference(d, _) if *d == v => false,
            Type::Function(ts, r, ..) => {
                Self::holds_type_var(data, r, v)
                    || ts.iter().any(|t| Self::holds_type_var(data, t, v))
            }
            _ => data.type_mentions(tp, v),
        }
    }

    /// The type an expression asks about (`sizeof(T)`) or reads (`f#read as T`).
    pub(crate) fn parse_asked_type(&mut self, name: &str) -> Option<Type> {
        self.type_place = TypePlace::Variant;
        self.parse_type(u32::MAX, name, false)
    }

    fn plain_enum(&self, d: u32) -> bool {
        d != u32::MAX && matches!(self.data.def(d).returned().base(), Type::Enum(_, false, _))
    }

    /// What definition `d` names: itself, or what the alias `d` stands for.  An alias used above
    /// its declaration was noted as the alias.
    fn behind_alias(&self, d: u32) -> u32 {
        let mut d = d;
        for _ in 0..self.data.definitions() {
            if self.data.def_type(d) != DefType::Type {
                break;
            }
            match self.data.def(d).returned().base() {
                Type::Reference(next, _) if *next != d => d = *next,
                _ => break,
            }
        }
        d
    }

    /// Every enum is known once the first pass has read the program.
    pub(super) fn refuse_variant_mentions(&mut self) {
        let mentions = std::mem::take(&mut self.variant_mentions);
        for (i, m) in mentions.iter().enumerate() {
            let def = self.behind_alias(m.def);
            let parent = self.data.def(def).parent();
            if self.data.def_type(def) != DefType::EnumValue
                || parent == u32::MAX
                || (m.alias && !self.plain_enum(parent))
                || mentions[..i].iter().any(|o| o.at == m.at)
            {
                continue;
            }
            let name = self.data.def(def).name.clone();
            let whole = self.data.def(parent).name.clone();
            let msg = if self.plain_enum(parent) {
                Self::plain_value_type(&name, &whole)
            } else if let Some(kind) = m.keyed {
                format!(
                    "`{name}` is one variant of `{whole}`, and `{kind}` holds values of the \
                     whole enum — put the key in a struct beside the value: \
                     `struct Row {{ id: integer, value: {whole} }}`, `{kind}<Row[id]>`"
                )
            } else {
                format!(
                    "`{name}` is one variant of `{whole}`, and only a parameter takes one \
                     variant — write `{whole}` here"
                )
            };
            diagnostic_at!(self.lexer, &m.at, Level::Error, "{msg}");
        }
    }

    /// The refusal of a plain enum's value written as a type.
    pub(crate) fn plain_value_type(name: &str, whole: &str) -> String {
        format!(
            "'{name}' is a value of the plain enum '{whole}', not a type — nothing ever has \
             type '{name}', so it cannot be a parameter, field or result type; take a \
             '{whole}' and 'match' on its value"
        )
    }
}
