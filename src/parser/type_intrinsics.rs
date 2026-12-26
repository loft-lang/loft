// Copyright (c) 2022-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later

//! The type intrinsics: `sizeof` of a type or a value (the packed size a field or element
//! takes, @F45), `type_name` and `type_of` (`@FR-G-Mono`), and telling a parenthesised tuple
//! type from an expression.  A part of control flow split out of `control.rs`; the others are
//! listed there.

use super::{
    DefType, Level, LexItem, Parser, Type, Value, diagnostic_format, v_block, v_if, v_set,
};
use crate::data::Deps;

impl Parser {
    // <size> ::= ( <type> | <var> ) ')'
    /// `sizeof(TYPE)` and `sizeof(expr)` — @F45, `LOFT_DATA.md` § Sizeof: the packed size a
    /// type takes as a struct field or vector element, and for an expression the size of ITS
    /// type.  Both spellings ask [`Self::packed_size`], so they cannot answer apart; only a
    /// struct-enum VALUE is sized at runtime, by the variant it holds.
    pub(crate) fn parse_size(&mut self, val: &mut Value) -> Type {
        let mut found = false;
        let lnk = self.lexer.link();
        if self.paren_type_ahead() {
            // `sizeof((integer, text))` — a tuple TYPE, which the expression parser would read
            // as a tuple of null values (loft#1781).
            found = true;
            if let Some(tp) = self.parse_type_full(u32::MAX, false)
                && !self.first_pass
            {
                *val = Value::Int(self.packed_size(&tp, u32::MAX));
            }
        } else if let Some(id) = self.lexer.has_identifier() {
            // `sizeof(T)` inside a generic: `T` is the type variable, whose placeholder no source
            // can spell (`T#1`), so the bare name resolved nowhere and was read as an unknown
            // variable (loft#2054).
            if self.vars.var(crate::variables::VarName::written(&id)) == u16::MAX
                && self.data.def_nr(&id) == u32::MAX
                && self.data.is_type_var_spelling(&id)
                && let Some(tp) = self.parse_type(u32::MAX, &id, false)
            {
                found = true;
                if !self.first_pass {
                    *val = self.sizeof_value(&tp, u32::MAX);
                }
            }
            // Under the 32-bit regime `integer` names the `i32` def, whose `size(4)` applies.
            let d_nr = if found {
                u32::MAX
            } else {
                self.data.def_nr(self.width32_name(&id))
            };
            if d_nr != u32::MAX
                && self.data.def_type(d_nr) != DefType::EnumValue
                && !self.type_word_starts_a_value()
            {
                if !self.first_pass && self.data.def_type(d_nr) == DefType::Unknown {
                    // Still unresolved after pass 2, so this is not a forward reference:
                    // those resolve in `resolve_deferred_unknowns` and take the branch
                    // below with a real size.  It is a typo.  Accepting it silently left
                    // `*val` at its `Null` initialiser, so `sizeof(NoSuchType)` answered
                    // `null` and that null flowed on as a value (loft#933).  Still marked
                    // `found`, so the expression path below adds no cascade.
                    found = true;
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Undefined type {id} — sizeof needs a variable or a declared type"
                    );
                } else if let Some(tp) = self.parse_type(u32::MAX, &id, false) {
                    found = true;
                    if !self.first_pass {
                        // `d_nr` is the def of the name the user typed — the alias `i32`, not
                        // the `integer` it collapses to — so its forced `size(N)` applies.
                        *val = self.sizeof_value(&tp, d_nr);
                    }
                }
            }
        }
        if !found {
            let mut drop = Value::Null;
            self.lexer.revert(lnk);
            let tp = self.expression(&mut drop);
            if let Type::Enum(enum_nr, true, _) = *tp.base() {
                found = true;
                if !self.first_pass {
                    // A struct-enum value: its size is its VARIANT's, known at runtime — a
                    // nullable one's too, when a value is there (`hm[k].s`).  An ABSENT one
                    // holds no variant, so F45's general rule answers: the size of its TYPE,
                    // as `sizeof(Shape)` does, in every position (owner ruling, loft#1822).
                    let absent = self.packed_size(&tp, u32::MAX);
                    *val = self.variant_size(drop, enum_nr, absent);
                }
            } else if matches!(tp.base(), Type::Tuple(_)) || self.data.type_elm(&tp) != u32::MAX {
                found = true;
                if !self.first_pass {
                    // The expression's TYPE, sized exactly as its spelling would be — a narrow
                    // integer is its packed width, a collection its 4-byte field, a tuple its
                    // stored `__tuple<…>` record.  Sized by `type_elm` instead, a `u8` read 8,
                    // a `vector<Point>` its element's size and a keyed collection 0 (loft#1779).
                    *val = self.sizeof_value(&tp, u32::MAX);
                }
            }
        }
        if !self.first_pass && !found {
            diagnostic!(
                self.lexer,
                Level::Error,
                "Expect a variable or type after sizeof"
            );
        }
        self.lexer.token(")");
        self.count_type()
    }

    /// `sizeof` of a struct-enum value: the size of the variant it holds (@F45).
    ///
    /// The variant is read from the value's DISCRIMINANT — the byte `is` and `match` test,
    /// `OpGetEnum(v, 0)` — so the answer is right wherever the value sits.  Reading the record
    /// header instead answered for a standalone record only: an element of a vector, a field
    /// of a struct, of a hash entry or of a vector element sized its CONTAINER (4, 56, 40, 8)
    /// (loft#1822).  The value is evaluated once, into the discriminant; each variant's size
    /// is known here, so the answer is a chain over it; an absent value (discriminant 0, no
    /// variant) answers `absent`, its type's size.
    fn variant_size(&mut self, value: Value, enum_nr: u32, absent: i32) -> Value {
        let d = self.create_unique("sizeof_disc", &self.count_type());
        self.vars.defined(d);
        let get_enum = self.cl("OpGetEnum", &[value, Value::Int(0)]);
        let disc = self.cl("OpConvIntFromEnum", &[get_enum]);
        let variants: Vec<u32> = self
            .data
            .children_of(enum_nr)
            .filter(|&c| self.data.def_type(c) == DefType::EnumValue)
            .collect();
        let mut chain = Value::Int(absent);
        for c in variants.into_iter().rev() {
            let nr = match self.data.def(c).attributes().first().map(|a| &a.value) {
                Some(Value::Enum(nr, _)) => i32::from(*nr),
                _ => continue,
            };
            let size = i32::from(self.database.size(self.data.def(c).known_type()));
            let test = self.cl("OpEqInt", &[Value::Var(d), Value::Int(nr)]);
            chain = v_if(test, Value::Int(size), chain);
        }
        v_block(
            vec![v_set(d, disc), chain],
            self.count_type(),
            "sizeof variant",
        )
    }

    /// The packed size `tp` takes as a struct field or vector element — THE size `sizeof`
    /// answers, for a type spelled and for an expression's type alike (@F45).  `alias` is the
    /// def of a spelled type name (`i32`, `vector`), whose declared `size(N)` wins; an
    /// expression passes `u32::MAX` and a collection then asks its kind's def the same way.
    /// `@FR-G-Mono` — the value a `sizeof` of `tp` lowers to: its packed size, or, for a bare
    /// type variable (a generic's `T`, store size 0 in the template), a marker each monomorph
    /// sizes at the type it binds — the template's 0 survived instantiation (loft#2054).
    fn sizeof_value(&mut self, tp: &Type, alias: u32) -> Value {
        if let Type::Reference(d, _) = tp.base()
            && self.data.is_type_var_placeholder(*d)
        {
            return Value::Call(
                self.data.def_nr("OpSizeofRef"),
                vec![Value::Int(Self::SIZEOF_PENDING), Value::Int(*d as i32)],
            );
        }
        Value::Int(self.packed_size(tp, alias))
    }

    pub(super) fn packed_size(&mut self, tp: &Type, alias: u32) -> i32 {
        if let Some(n) = self.data.forced_size(alias) {
            return i32::from(n);
        }
        match tp.base() {
            Type::Integer(spec) => {
                if let Some(n) = spec.forced_size {
                    return i32::from(n.get());
                }
                let packed = tp.size(false);
                if packed > 0 {
                    return i32::from(packed);
                }
            }
            Type::Vector(..)
            | Type::Sorted(..)
            | Type::Index(..)
            | Type::Hash(..)
            | Type::Radix(..)
            | Type::Trie(..) => {
                // Every collection field is one 4-byte record pointer.  `vector`, `sorted`,
                // `index` and `hash` declare it (`type vector size(4)`); `spatial` and `trie`
                // are bare forward declarations, so they take the `vector` declaration's.
                let own = self.data.forced_size(self.data.type_def_nr(tp));
                if let Some(n) = own.or_else(|| self.data.forced_size(self.data.def_nr("vector"))) {
                    return i32::from(n);
                }
            }
            Type::Tuple(elems) => {
                // `(L-Tuple)`: a stored tuple is the synthetic `__tuple<…>` struct, packed as a
                // struct is.  Registered on both passes (idempotent), as a tuple type in any
                // declaration registers it, so the first pass's layout covers it.
                let elems = elems.clone();
                let d = self.data.tuple_def(&mut self.lexer, &elems);
                if d == u32::MAX {
                    return 0;
                }
                crate::typedef::lay_out_late(&mut self.data, &mut self.database, d);
                return i32::from(self.database.size(self.data.def(d).known_type()));
            }
            _ => {}
        }
        i32::from(
            self.database
                .size(self.data.def(self.data.type_elm(tp)).known_type()),
        )
    }

    /// Does a parenthesised tuple TYPE follow — `(integer, text)` — rather than an expression?
    /// True when the first element is a declared type and no variable in scope (the question
    /// the bare-name branch of `sizeof` / `type_name` answers for an unparenthesised name), or
    /// itself such a tuple, AND a `,` follows it inside the parentheses: `(Point)` and `(a)`
    /// stay expressions.  The lexer is left where it was.
    fn paren_type_ahead(&mut self) -> bool {
        if !self.lexer.peek_token("(") {
            return false;
        }
        let lnk = self.lexer.link();
        self.lexer.has_token("(");
        let first_is_type = if self.lexer.peek_token("(") {
            self.paren_type_ahead()
        } else {
            self.lexer.has_identifier().is_some_and(|id| {
                let d_nr = self.data.def_nr(&id);
                self.vars.var(crate::variables::VarName::written(&id)) == u16::MAX
                    && d_nr != u32::MAX
                    && matches!(
                        self.data.def_type(d_nr),
                        DefType::Type | DefType::Struct | DefType::Enum | DefType::Vector
                    )
            })
        };
        let mut comma = false;
        if first_is_type {
            let mut depth = 1;
            loop {
                if self.lexer.has_token("(") {
                    depth += 1;
                } else if self.lexer.has_token(")") {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                } else if depth == 1 && self.lexer.has_token(",") {
                    comma = true;
                    break;
                } else if self.lexer.peek().has == LexItem::None {
                    break;
                } else {
                    self.lexer.cont();
                }
            }
        }
        self.lexer.revert(lnk);
        first_is_type && comma
    }

    /// `type_name(expr)` — compile-time intrinsic that returns the static type
    /// of `expr` as a text constant.  Works on both type names and expressions:
    /// `type_name(integer)`, `type_name(my_var)`, `type_name(1 + 2)`.
    /// After `sizeof(` / `type_name(` and a word naming a declared type: does the word start
    /// an EXPRESSION instead — a struct literal `TPt { … }` or a qualified variant
    /// `TSh::TCi { … }`?  Read as the bare type, the literal's `{` met `)` and the call was
    /// refused (loft#2082); the expression path synthesises the same type (`@FR-T-Syn`).
    fn type_word_starts_a_value(&self) -> bool {
        self.lexer.peek_token("{") || self.lexer.peek_token("::")
    }

    /// `@FR-G-Mono` — the store type id `type_of` resolves a concrete `tp` to.
    pub(super) fn reflect_type_id(&mut self, tp: &Type) -> u16 {
        match tp.peel_link() {
            Type::Boolean => self.database.name("boolean"),
            Type::Character => self.database.name("character"),
            other => self.get_type(&other.clone()),
        }
    }

    /// The type a pending reflection asks of, carried in the body: an empty block whose result
    /// it is, so the substitution makes it the instance's and a header renumbers it.
    pub(super) fn pending_type(tp: &Type) -> Value {
        v_block(Vec::new(), tp.without_deps(), Self::TV_TYPE)
    }

    /// `@FR-G-Mono` — the value `type_name(tp)` lowers to: its display name, or a pending marker
    /// resolved per monomorph when `tp` mentions a type variable.
    pub(super) fn type_name_value(&mut self, tp: &Type) -> Value {
        if self.data.mentions_type_var(tp) {
            return Value::Call(
                0,
                vec![Value::Int(Self::TYPE_NAME_PENDING), Self::pending_type(tp)],
            );
        }
        Value::Text(self.data.display_type_name(tp))
    }

    pub(crate) fn parse_type_name(&mut self, val: &mut Value) -> Type {
        // The call answers a text on both passes.  Pass 2 writes the name below; pass 1 cannot
        // name every type yet, but left `*val` as the caller passed it, so a bind's place test
        // (`is_copied_place`) read that instead and `c = type_name(T { … })` was marked
        // `copy_bound` for a text literal no place holds.
        if self.first_pass {
            *val = Value::Text(String::new());
        }
        // Try parsing as a type name first (like sizeof does).
        let mut found = false;
        let lnk = self.lexer.link();
        if self.paren_type_ahead() {
            // `type_name((integer, text))` — a tuple TYPE; read as an expression it was a tuple
            // of null values and rendered `(null, null)` (loft#1781).
            found = true;
            if let Some(tp) = self.parse_type_full(u32::MAX, false)
                && !self.first_pass
            {
                *val = self.type_name_value(&tp);
            }
        } else if let Some(id) = self.lexer.has_identifier() {
            let d_nr = self
                .cur_type_vars
                .iter()
                .find(|(n, _)| *n == id)
                .map_or_else(|| self.data.def_nr(&id), |(_, h)| *h);
            if d_nr != u32::MAX
                && self.data.def_type(d_nr) != DefType::EnumValue
                && !self.type_word_starts_a_value()
            {
                if !self.first_pass && self.data.def_type(d_nr) == DefType::Unknown {
                    // Same unresolved-name case `parse_size` handles above, and it was
                    // silent here for the same reason: `*val` kept its `Null` initialiser,
                    // so `type_name(NoSuchType)` rendered `null` as if that were the name
                    // of a type (loft#933).
                    found = true;
                    diagnostic!(
                        self.lexer,
                        Level::Error,
                        "Undefined type {id} — type_name needs a variable or a declared type"
                    );
                } else if let Some(tp) = self.parse_type(u32::MAX, &id, false) {
                    found = true;
                    if !self.first_pass {
                        *val = self.type_name_value(&tp);
                    }
                }
            }
        }
        if !found {
            let mut drop = Value::Null;
            self.lexer.revert(lnk);
            let tp = self.expression(&mut drop);
            if !self.first_pass {
                *val = self.type_name_value(&tp);
            }
        }
        self.lexer.token(")");
        Type::Text(Deps::none())
    }
}
