// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, types and code as text

//! How a type is written for a user, in loft and in Rust, and the dump of a definition's code.

use super::{Block, Context, Data, IntegerSpec, Type, Value};
use crate::diagnostics::{Diagnostics, Level};
use crate::variables::Function;
use std::io::{Result, Write};
use std::num::NonZeroU8;

struct Into {
    str: String,
}

impl Write for Into {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        self.str += &String::from_utf8_lossy(buf);
        Ok(self.str.len())
    }

    fn flush(&mut self) -> Result<()> {
        Ok(())
    }

    fn write_all(&mut self, buf: &[u8]) -> Result<()> {
        self.write(buf)?;
        Ok(())
    }
}

impl Data {
    /// A type's name with every integer spelled `integer`, whatever its width or range.
    ///
    /// This is the spelling the API surface RECORDS (`api_surface::signature_of`): its
    /// signature strings are compared across library versions, so it is a contract, not a
    /// label, and renaming a width there would read as an API change.  Text shown to a
    /// reader wants [`Self::display_type_name`], which names the width.
    #[must_use]
    pub fn type_name_str(&self, tp: &Type) -> String {
        self.type_name_with(tp, false)
    }

    /// `@FR-F-Default-Fit` — the cure a refusal appends when a function value stands where a
    /// function type naming only its first parameters is written: the small function that calls
    /// it.  Empty for any other pair.
    #[must_use]
    pub fn fewer_parameters_cure(&self, from: &Type, to: &Type) -> String {
        let (Type::Function(have, ret, ..), Type::Function(want, want_ret, ..)) =
            (from.base(), to.base())
        else {
            return String::new();
        };
        if have.len() <= want.len()
            || !ret.is_equal(want_ret)
            || !have.iter().zip(want).all(|(h, w)| h.is_equal(w))
        {
            return String::new();
        }
        let params: Vec<String> = want
            .iter()
            .zip('a'..='z')
            .map(|(t, n)| format!("{n}: {}", self.written_type_name(t)))
            .collect();
        let answers = if matches!(want_ret.base(), Type::Void) {
            String::new()
        } else {
            format!(" -> {}", self.written_type_name(want_ret))
        };
        format!(
            " — it has {} parameters and {} are given: write a function that calls it, \
             `fn({}){answers} {{ … }}`",
            have.len(),
            want.len(),
            params.join(", ")
        )
    }

    /// A type as its author can write it back into the source — the spelling a refusal's
    /// cure names (`cast with \`as u8?\``).  An integer, nullable or not, is named by its
    /// alias or range ([`Self::display_type_name`]); every other type keeps its
    /// [`Type::source_name`], which carries a keyed collection's keys.  `source_name` alone
    /// spells a ranged integer `integer(0, 255)`, which does not parse, so a cure written
    /// with it could not be pasted (loft#1786's class).
    #[must_use]
    pub fn written_type_name(&self, tp: &Type) -> String {
        if matches!(tp.base(), Type::Integer(_)) {
            self.display_type_name(tp)
        } else {
            tp.source_name(self)
        }
    }

    /// A type's name as a reader should see it — `type_name()`, advice, hover text: an
    /// integer is named by its alias (`u8`, `i16`, a user's `type Lim = …`) or its range
    /// (`integer limit(0, 10)`), inside a collection or a function type too (loft#1824).
    #[must_use]
    pub fn display_type_name(&self, tp: &Type) -> String {
        self.type_name_with(tp, true)
    }

    /// An integer type's name as its author can write it back — the one home for the
    /// narrowing diagnostics and [`Self::display_type_name`] alike.  A full-width `integer`
    /// keeps its own name: an alias of it (`type Count = integer`) must not rename every
    /// integer.  A standard alias is named by its RANGE, never by width and sign alone —
    /// `u32` and `i32` share a width, and a declared `integer limit(1000, 1100) size(1)` is
    /// not a `u8` (loft#1641, loft#1247).  Otherwise the alias the author declared, and with
    /// none, the range spelled as the author wrote it — `integer(0, 10)`, the type's own key,
    /// is no syntax the parser reads, so a cure built from it could not be typed back in.
    #[must_use]
    pub fn integer_name(&self, t: &Type) -> String {
        // A nullable integer keeps its source spelling (the `?` is part of the name); only a
        // plain integer is named by its range here (@FR-N-Shape: the nullability is asked, not
        // left to a missing arm).
        let (inner, nullable) = t.peel_optional();
        match inner {
            Type::Integer(s) if !nullable => self.integer_spec_name(s),
            _ => t.source_name(self),
        }
    }

    /// [`Self::integer_name`] for a spec — the one home of an integer's SOURCE spelling, which
    /// every message also reads through [`Type::source_name`] (loft#1938: an element or a
    /// parameter written `u8` read `integer(0, 255)`, a key no parser reads back).
    #[must_use]
    pub fn integer_spec_name(&self, s: &IntegerSpec) -> String {
        if s.forced_size.is_none() {
            if let Some(name) = s.source_name() {
                return name.to_string();
            }
            return self.integer_alias_any_source(s, false).map_or_else(
                || format!("integer limit({}, {})", s.min, s.max),
                str::to_string,
            );
        }
        let named = match (s.min, s.max) {
            (0, 255) => Some("u8"),
            (-128, 127) => Some("i8"),
            (0, 65535) => Some("u16"),
            (-32768, 32767) => Some("i16"),
            (0, 4_294_967_295) => Some("u32"),
            _ if s.is_signed32_template() => Some("i32"),
            _ => None,
        };
        if let Some(n) = named {
            return n.to_string();
        }
        self.integer_alias_any_source(s, false).map_or_else(
            || format!("integer limit({}, {})", s.min, s.max),
            str::to_string,
        )
    }

    fn type_name_with(&self, tp: &Type, named: bool) -> String {
        let name = |t: &Type| self.type_name_with(t, named);
        match tp {
            Type::Optional(inner) => format!("{}?", name(inner)),
            Type::Unknown(_) => "unknown".to_string(),
            Type::Null => "null".to_string(),
            Type::Void => "void".to_string(),
            Type::Never => "never".to_string(),
            Type::Integer(_) if named => self.integer_name(tp),
            Type::Integer(_) => "integer".to_string(),
            Type::Boolean => "boolean".to_string(),
            Type::Float => "float".to_string(),
            Type::Single => "single".to_string(),
            Type::Character => "character".to_string(),
            Type::Text(_) => "text".to_string(),
            Type::Keys => "keys".to_string(),
            // An instance of a generic struct is its template applied to its arguments, each
            // named as the reader wrote it (`TBox<u8>`) — its def name is the instance KEY,
            // which carries the argument's range and width (`TBox<integer(0, 255)s1>`) and is
            // no type a program can write (loft#2072, loft#1824's class).  Only the reader's
            // spelling: `type_name_str` is the API surface's recorded contract.
            Type::Enum(d_nr, _, _) | Type::Reference(d_nr, _)
                if named && self.def(*d_nr).instance_of != u32::MAX =>
            {
                let d = self.def(*d_nr);
                let args: Vec<String> = d.instance_args.iter().map(&name).collect();
                format!("{}<{}>", self.def(d.instance_of).name, args.join(", "))
            }
            Type::Enum(d_nr, _, _) | Type::Reference(d_nr, _) => self.def(*d_nr).name.clone(),
            Type::RefVar(inner) => format!("&{}", name(inner)),
            Type::Vector(inner, _) => format!("vector<{}>", name(inner)),
            Type::Sorted(d_nr, _, _) => format!("sorted<{}>", self.def(*d_nr).name),
            Type::Index(d_nr, _, _) => format!("index<{}>", self.def(*d_nr).name),
            Type::Hash(d_nr, _, _) => format!("hash<{}>", self.def(*d_nr).name),
            Type::Routine(_) => "fn".to_string(),
            Type::Function(args, ret, ..) => {
                let args_s: Vec<String> = args.iter().map(&name).collect();
                format!("fn({}) -> {}", args_s.join(", "), name(ret))
            }
            Type::Iterator(inner, _, keeps) => {
                format!("iterator<{}{}>", name(inner), keeps.render())
            }
            Type::Rewritten(inner) => name(inner),
            Type::Radix(d_nr, _, _) => format!("spatial<{}>", self.def(*d_nr).name),
            Type::Trie(d_nr, key, _) => format!("trie<{}[{key}]>", self.def(*d_nr).name),
            Type::Tuple(elems) => {
                let es: Vec<String> = elems.iter().map(&name).collect();
                format!("({})", es.join(", "))
            }
        }
    }

    /**
    Return the rust type for definitions.
    # Panics
    When the rust type cannot be determined.
    */
    #[must_use]
    pub fn rust_type(&self, tp: &Type, context: &Context) -> String {
        if context == &Context::Reference {
            let mut result = String::new();
            result += "&";
            result += &self.rust_type(tp, &Context::Argument);
            return result;
        }
        match tp {
            // A declared `size(N)` picks the Rust type, the same way it picks the
            // storage width in `variables::size`.  The range ladder below has no
            // 4-byte rung, so without this a `size(4)` alias would be READ as an
            // `i64` while being WRITTEN as 4 bytes — the reader and the writer
            // disagreeing about one operand, which is how loft#654's jump
            // displacement silently landed in the wrong place.  Inert for every
            // alias that predates it: `u8` / `i8` / `u16` / `i16` force exactly
            // what the ladder already gives them, and plain `integer` forces
            // nothing.
            Type::Integer(s) if s.forced_size.map(NonZeroU8::get) == Some(4) => {
                if i64::from(s.min) >= 0 { "u32" } else { "i32" }
            }
            Type::Integer(s) if s.range() - 1 <= 255 && i64::from(s.min) >= 0 => "u8",
            Type::Integer(s) if s.range() - 1 <= 65536 && i64::from(s.min) >= 0 => "u16",
            Type::Integer(s) if s.range() - 1 <= 255 => "i8",
            Type::Integer(s) if s.range() - 1 <= 65536 => "i16",
            Type::Integer(_) => "i64",
            Type::Enum(_, false, _) => "u8",
            Type::Text(_) if context == &Context::Variable => "String",
            Type::Text(_) => "Str",
            // @PLN17: boolean is tri-state in storage (0/1/255).  The variable
            // form holds the raw byte (`u8`, null-capable); the expression form is
            // a 2-state `bool`.  Mirrors the text String/Str Context split above.
            Type::Boolean if context == &Context::Variable => "u8",
            Type::Boolean => "bool",
            Type::Float => "f64",
            Type::Single => "f32",
            Type::Character => "char",
            Type::Reference(_, _)
            | Type::Vector(_, _)
            | Type::Hash(_, _, _)
            | Type::Sorted(_, _, _)
            | Type::RefVar(_)
            | Type::Enum(_, true, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _)
            | Type::Index(_, _, _) => "DbRef",
            Type::Routine(_) => "u32",
            Type::Unknown(_) => "??",
            Type::Iterator(..) => "Iterator",
            Type::Keys => "&[Key]",
            // @PLN25: `Optional(τ)` shares its base's Rust type (sentinel storage) — mirrors
            // the `rust_spelling::rust_type` twin. Missing this panicked the native bridge
            // generator on an `integer?`/`text?` attribute.
            Type::Optional(inner) => return self.rust_type(inner, context),
            _ => panic!("Incorrect type {}", tp.name(self)),
        }
        .to_string()
    }

    pub fn find_unused(&self, diagnostics: &mut Diagnostics) {
        for (d_nr, def) in self.definitions.iter().enumerate() {
            if self.used_definitions.contains(&(d_nr as u32)) {
                for (a_nr, attr) in def.attributes.iter().enumerate() {
                    if !self.used_attributes.contains(&(d_nr as u32, a_nr)) {
                        diagnostics.add(
                            Level::Warning,
                            &format!(
                                "Unused field {}.{} at {}",
                                def.name, attr.name, def.position
                            ),
                        );
                    }
                }
            } else {
                diagnostics.add(
                    Level::Warning,
                    &format!("Unused definition {} at {}", def.name, def.position),
                );
            }
        }
    }

    /**
    Dump the internal parse tree to the standard output.
    # Panics
    Will not, this is to internal data structures instead of a file.
    */
    pub fn dump(&self, d_nr: u32) {
        let mut vars = Function::copy(&self.body(d_nr).variables);
        let mut s = Into { str: String::new() };
        self.show_code(&mut s, &mut vars, &self.body(d_nr).code, 0, true)
            .unwrap();
        println!("dump {}", s.str);
    }

    /**
    Dump the internal parse tree to the standard output.
    # Panics
    Will not, this is to internal data structures instead of a file.
    */
    pub fn dump_fn(&self, value: &Value, vars: &Function) {
        let mut vars = Function::copy(vars);
        let mut s = Into { str: String::new() };
        self.show_code(&mut s, &mut vars, value, 0, true).unwrap();
        println!("dump_fn {}", s.str);
    }

    /**
    Dump the internal parse tree to file.
    # Panics
    On incorrect rewritten code
    # Errors
    When the file cannot be written.
    */
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per form of `Value`, the nested forms recursing"
    )]
    pub fn show_code(
        &self,
        write: &mut dyn Write,
        vars: &mut Function,
        value: &Value,
        indent: u32,
        start: bool,
    ) -> Result<()> {
        if start {
            for _i in 0..indent {
                write!(write, "  ")?;
            }
        }
        match value {
            Value::Null => write!(write, "null"),
            Value::Int(i) => write!(write, "{i}i32"),
            Value::Enum(e, tp) => write!(write, "{e}u8({tp})"),
            Value::Boolean(true) => write!(write, "true"),
            Value::Boolean(_) => write!(write, "false"),
            Value::Float(f) => write!(write, "{f}f64"),
            Value::Long(l) => write!(write, "{l}i64"),
            Value::Single(f) => write!(write, "{f}f32"),
            Value::Text(t) => write!(write, "\"{t}\""),
            Value::Iter(_, _, _, _) => panic!("Rewrite!"),
            Value::Call(t, ex) => {
                write!(write, "{}(", self.def(*t).name)?;
                for (v_nr, v) in ex.iter().enumerate() {
                    if v_nr > 0 {
                        write!(write, ", ")?;
                    }
                    self.show_code(write, vars, v, indent, false)?;
                }
                write!(write, ")")
            }
            Value::CallRef(v, ex) => {
                write!(write, "fn_ref[{v}](")?;
                for (i, a) in ex.iter().enumerate() {
                    if i > 0 {
                        write!(write, ", ")?;
                    }
                    self.show_code(write, vars, a, indent, false)?;
                }
                write!(write, ")")
            }
            Value::Block(bl) => self.show_block(write, vars, bl, indent),
            Value::Var(v) => write!(write, "{}({})", vars.name(*v), vars.scope(*v)),
            Value::Set(v, to) => {
                if *v == u16::MAX {
                    write!(write, "unknown(??):?? = ")?;
                } else {
                    write!(
                        write,
                        "{}({}):{} = ",
                        vars.name(*v),
                        vars.scope(*v),
                        vars.tp(*v).show(self, vars)
                    )?;
                }
                self.show_code(write, vars, to, indent, false)
            }
            Value::Return(ex) => {
                write!(write, "return ")?;
                self.show_code(write, vars, ex, indent, false)
            }
            Value::Insert(i) => self.show_insert(write, vars, i, indent),
            Value::Break(v) => write!(write, "break({v})"),
            Value::Continue(v) => write!(write, "continue({v})"),
            Value::If(test, t, f) => {
                write!(write, "if ")?;
                self.show_code(write, vars, test, indent, false)?;
                write!(write, " ")?;
                self.show_code(write, vars, t, indent, false)?;
                write!(write, " else ")?;
                self.show_code(write, vars, f, indent, false)
            }
            Value::Loop(lp) => self.show_loop(write, vars, lp, indent),
            Value::Drop(v) => {
                write!(write, "drop ")?;
                self.show_code(write, vars, v, indent, false)
            }
            Value::Keys(keys) => {
                write!(write, "&{keys:?}")
            }
            Value::Line(line) => write!(write, "[{line}] "),
            Value::Tuple(elems) => {
                write!(write, "(")?;
                for (i, e) in elems.iter().enumerate() {
                    if i > 0 {
                        write!(write, ", ")?;
                    }
                    self.show_code(write, vars, e, indent, false)?;
                }
                write!(write, ")")
            }
            Value::TupleGet(var, idx) => {
                write!(write, "{}.{idx}", vars.name(*var))
            }
            Value::TuplePut(var, idx, val) => {
                write!(write, "{}.{idx} = ", vars.name(*var))?;
                self.show_code(write, vars, val, indent, false)
            }
            Value::Yield(inner) => {
                write!(write, "yield ")?;
                self.show_code(write, vars, inner, indent, false)
            }
            Value::FnRef(d_nr, clos_var, _) => {
                write!(write, "FnRef({d_nr}, {})", vars.name(*clos_var))
            }
            Value::FnRefDnr(v_nr) => {
                write!(write, "FnRefDnr({})", vars.name(*v_nr))
            }
            Value::Parallel(arms) => {
                writeln!(write, "parallel {{")?;
                for arm in arms {
                    self.show_code(write, vars, arm, indent + 1, true)?;
                    writeln!(write, ";")?;
                }
                for _i in 0..indent {
                    write!(write, "  ")?;
                }
                write!(write, "}}")
            }
            // Plan-07 phase 1 — Span is transparent in pretty-print.
            Value::Span(b) => self.show_code(write, vars, &b.1, indent, start),
            // Phase 09 phase 00 step 0.7 — RawExpr is a codegen-internal
            // pretty-print should never see it (it's only created during
            // native emission, downstream of this IR walker).
            Value::RawExpr(s) => write!(write, "raw({s})"),
        }
    }

    fn show_block(
        &self,
        write: &mut dyn Write,
        vars: &mut Function,
        bl: &crate::data::Block,
        indent: u32,
    ) -> Result<()> {
        if !bl.operators.is_empty() {
            writeln!(
                write,
                "{{#{}({}):{}",
                bl.name,
                bl.scope,
                bl.result.show(self, vars)
            )?;
            let mut starting = true;
            for val in &bl.operators {
                self.show_code(write, vars, val, indent + 1, starting)?;
                starting = if matches!(val, Value::Line(_)) {
                    false
                } else {
                    writeln!(write, ";")?;
                    true
                };
            }
            for _i in 0..indent {
                write!(write, "  ")?;
            }
            write!(
                write,
                "}}#{}({}):{}",
                bl.name,
                bl.scope,
                bl.result.show(self, vars)
            )?;
        }
        Ok(())
    }

    fn show_loop(
        &self,
        write: &mut dyn Write,
        vars: &mut Function,
        lp: &Block,
        indent: u32,
    ) -> Result<()> {
        writeln!(write, "loop {{#{}_{}", lp.name, lp.scope)?;
        for val in &lp.operators {
            self.show_code(write, vars, val, indent + 1, true)?;
            writeln!(write, ";")?;
        }
        for _i in 0..indent {
            write!(write, "  ")?;
        }
        write!(write, "}}#{}_{}", lp.name, lp.scope)?;
        Ok(())
    }

    fn show_insert(
        &self,
        write: &mut dyn Write,
        vars: &mut Function,
        items: &[Value],
        indent: u32,
    ) -> Result<()> {
        writeln!(write, "{{ !! INSERT")?;
        for v in items {
            self.show_code(write, vars, v, indent + 1, true)?;
            writeln!(write)?;
        }
        for _i in 0..indent {
            write!(write, "  ")?;
        }
        write!(write, "}}")
    }
}

#[cfg(test)]
mod type_name_user_facing_tests {
    //! Plan-07 phase 6.1 — `Type::name()` must produce loft-surface
    //! syntax for every variant.  Pre-fix many variants fell through
    //! to the Display impl which lower-cased the debug format
    //! (e.g. `tuple([integer(...), text([])])`); user-visible error
    //! messages now render proper loft syntax.

    use crate::data::{Data, DefType, Deps, IntegerSpec, Type};
    use crate::lexer::Position;

    fn make_data() -> Data {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        d.add_def("Foo", &pos, DefType::Struct);
        d
    }

    #[test]
    fn unknown_renders_as_unknown() {
        let d = Data::new();
        assert_eq!(Type::Unknown(0).name(&d), "unknown");
    }

    #[test]
    fn null_renders_as_null() {
        let d = Data::new();
        assert_eq!(Type::Null.name(&d), "null");
    }

    #[test]
    fn void_renders_as_void() {
        let d = Data::new();
        assert_eq!(Type::Void.name(&d), "void");
    }

    #[test]
    fn never_renders_as_never() {
        let d = Data::new();
        assert_eq!(Type::Never.name(&d), "never");
    }

    #[test]
    fn boolean_renders_as_boolean() {
        let d = Data::new();
        assert_eq!(Type::Boolean.name(&d), "boolean");
    }

    #[test]
    fn float_renders_as_float() {
        let d = Data::new();
        assert_eq!(Type::Float.name(&d), "float");
    }

    #[test]
    fn single_renders_as_single() {
        let d = Data::new();
        assert_eq!(Type::Single.name(&d), "single");
    }

    #[test]
    fn character_renders_as_character() {
        let d = Data::new();
        assert_eq!(Type::Character.name(&d), "character");
    }

    #[test]
    fn integer_default_renders_as_integer() {
        let d = Data::new();
        assert_eq!(Type::Integer(IntegerSpec::signed32()).name(&d), "integer");
    }

    #[test]
    fn integer_byte_renders_as_byte() {
        let d = Data::new();
        let spec = IntegerSpec {
            min: 0,
            max: 256,
            not_null: false,
            forced_size: None,
        };
        assert_eq!(Type::Integer(spec).name(&d), "byte");
    }

    #[test]
    fn integer_bounded_renders_with_range() {
        let d = Data::new();
        let spec = IntegerSpec {
            min: 1,
            max: 99,
            not_null: false,
            forced_size: None,
        };
        assert_eq!(Type::Integer(spec).name(&d), "integer(1, 99)");
    }

    #[test]
    fn keys_renders_as_keys() {
        let d = Data::new();
        assert_eq!(Type::Keys.name(&d), "keys");
    }

    #[test]
    fn iterator_renders_with_inner_type() {
        let d = Data::new();
        let it = Type::Iterator(
            Box::new(Type::Boolean),
            Box::new(Type::Null),
            crate::data::CursorKeeps::NONE,
        );
        assert_eq!(it.name(&d), "iterator<boolean>");
    }

    #[test]
    fn tuple_renders_as_paren_csv() {
        let d = Data::new();
        let t = Type::Tuple(vec![Type::Boolean, Type::Text(Deps::none())]);
        assert_eq!(t.name(&d), "(boolean, text)");
    }

    #[test]
    fn function_void_return_omits_arrow() {
        let d = Data::new();
        let f = Type::Function(
            vec![Type::Boolean],
            Box::new(Type::Void),
            Deps::none(),
            crate::data::ConstParams::NONE,
        );
        assert_eq!(f.name(&d), "fn(boolean)");
    }

    /// loft#1540 — a `const` parameter of a function type is part of what the author reads.
    #[test]
    fn function_const_parameter_renders_const() {
        let d = Data::new();
        let f = Type::Function(
            vec![Type::Boolean, Type::Float],
            Box::new(Type::Void),
            Deps::none(),
            crate::data::ConstParams::from_flags([false, true]),
        );
        assert_eq!(f.name(&d), "fn(boolean, const float)");
    }

    #[test]
    fn function_with_return_includes_arrow() {
        let d = Data::new();
        let f = Type::Function(
            vec![Type::Boolean, Type::Float],
            Box::new(Type::Text(Deps::none())),
            Deps::none(),
            crate::data::ConstParams::NONE,
        );
        assert_eq!(f.name(&d), "fn(boolean, float) -> text");
    }

    #[test]
    fn reference_renders_struct_name() {
        let d = make_data();
        let foo_d_nr = d.def_nr("Foo");
        assert_eq!(Type::Reference(foo_d_nr, Deps::none()).name(&d), "Foo");
    }

    #[test]
    fn vector_of_text_renders_with_angle_brackets() {
        let d = Data::new();
        let v = Type::Vector(Box::new(Type::Text(Deps::none())), Deps::none());
        assert_eq!(v.name(&d), "vector<text>");
    }

    /// loft#956 — the four keyed collection kinds carried their key list into a
    /// diagnostic as a Rust debug dump: `index<Foo,[("id", true)]>` for what the
    /// source spells `index<Foo[id]>`. `trie` alone was right, so the target
    /// spelling was never in doubt. A `reduce` refusal naming the accumulator type
    /// is what put the string in front of a user.
    #[test]
    fn keyed_collections_render_their_keys_the_way_the_source_writes_them() {
        let d = make_data();
        let foo = d.def_nr("Foo");
        let asc = vec![("id".to_string(), true)];
        assert_eq!(
            Type::Index(foo, asc.clone(), Deps::none()).source_name(&d),
            "index<Foo[id]>"
        );
        assert_eq!(
            Type::Sorted(foo, asc, Deps::none()).source_name(&d),
            "sorted<Foo[id]>"
        );
        // `hash` and `spatial` carry no direction, so their keys are plain names.
        assert_eq!(
            Type::Hash(foo, vec!["id".to_string()], Deps::none()).source_name(&d),
            "hash<Foo[id]>"
        );
        assert_eq!(
            Type::Radix(foo, vec!["pos".to_string()], Deps::none()).source_name(&d),
            "spatial<Foo[pos]>"
        );
    }

    /// A DESCENDING key is written `-key`, and a multi-key list keeps its order and
    /// its per-field direction — the whole point of rendering the source spelling is
    /// that `index<Foo[nr, -key]>` can be pasted back into a program.
    #[test]
    fn a_descending_key_renders_with_its_minus() {
        let d = make_data();
        let foo = d.def_nr("Foo");
        let keys = vec![("nr".to_string(), true), ("key".to_string(), false)];
        assert_eq!(
            Type::Index(foo, keys, Deps::none()).source_name(&d),
            "index<Foo[nr, -key]>"
        );
    }

    /// `name` is the SCHEMA KEY, not a renderer: `typedef` builds wrapper type names
    /// from it and `state` looks stores up by it. Re-spelling a keyed type here
    /// re-identifies it — generated `init()` replays a different type order and the
    /// emitted Rust references a temp no line binds (rustc E0425). This test exists
    /// to make that cost visible at the point of temptation: the ugly spelling is
    /// load-bearing, and `source_name` is where the pretty one lives.
    #[test]
    fn name_is_the_schema_key_and_keeps_its_spelling() {
        let d = make_data();
        let foo = d.def_nr("Foo");
        assert_eq!(
            Type::Index(foo, vec![("id".to_string(), true)], Deps::none()).name(&d),
            r#"index<Foo,[("id", true)]>"#
        );
        // Everything that is not keyed answers identically through both.
        let v = Type::Vector(Box::new(Type::Text(Deps::none())), Deps::none());
        assert_eq!(v.source_name(&d), v.name(&d));
    }

    #[test]
    fn vector_of_unknown_renders_as_bare_vector() {
        let d = Data::new();
        let v = Type::Vector(Box::new(Type::Unknown(0)), Deps::none());
        assert_eq!(v.name(&d), "vector");
    }

    #[test]
    fn ref_var_renders_with_ampersand() {
        let d = Data::new();
        let r = Type::RefVar(Box::new(Type::Text(Deps::none())));
        assert_eq!(r.name(&d), "&text");
    }

    // `@FR-N-Shape` — the rule as an executable property: every SHAPE verb answers the same
    // for `τ` and for `τ?`.  It goes red if a peel is reverted, which is what a `.base()` in a
    // verb body cannot say for itself, and it is the cell that lets the verbs be fixed once
    // instead of one caller at a time.
    //
    // The spread is one τ per storage class the model has, because the rule is about STORAGE:
    // the in-band scalars, the out-of-band handles, a value enum beside a record enum (they
    // differ in `is_ref`, which is exactly what these verbs read), and a tuple.
    fn shape_spread() -> Vec<(&'static str, Type)> {
        use crate::data::I64;
        let d = Deps::none();
        vec![
            ("integer", I64.clone()),
            ("float", Type::Float),
            ("boolean", Type::Boolean),
            ("character", Type::Character),
            ("text", Type::Text(d.clone())),
            ("reference", Type::Reference(7, d.clone())),
            ("vector", Type::Vector(Box::new(I64.clone()), d.clone())),
            ("hash", Type::Hash(7, vec!["k".to_string()], d.clone())),
            (
                "sorted",
                Type::Sorted(7, vec![("k".to_string(), true)], d.clone()),
            ),
            (
                "index",
                Type::Index(7, vec![("k".to_string(), true)], d.clone()),
            ),
            ("record enum", Type::Enum(7, true, d.clone())),
            ("value enum", Type::Enum(7, false, d.clone())),
            (
                "tuple",
                Type::Tuple(vec![I64.clone(), Type::Text(d.clone())]),
            ),
        ]
    }

    #[test]
    fn every_shape_verb_answers_alike_for_a_nullable_type() {
        use crate::data::is_scalar;
        for (name, bare) in shape_spread() {
            let opt = Type::optional(bare.clone());
            assert_eq!(
                is_scalar(&bare),
                is_scalar(&opt),
                "is_scalar disagrees about {name} and {name}?"
            );
            assert_eq!(
                bare.heap_def_nr(),
                opt.heap_def_nr(),
                "heap_def_nr disagrees about {name} and {name}?"
            );
            assert_eq!(
                bare.heap_dep(),
                opt.heap_dep(),
                "heap_dep disagrees about {name} and {name}?"
            );
            // The dep family was already transparent (`@PLN25 — Optional is dep-transparent`);
            // these are the controls that keep it that way, and they are why the audit listing
            // `borrow_deps` as opaque is a FALSE POSITIVE — its own match names `Rewritten`
            // with no `Optional` arm and delegates to a body that peels.
            assert_eq!(
                bare.depend(),
                opt.depend(),
                "depend disagrees about {name}?"
            );
            assert_eq!(
                bare.borrow_deps(),
                opt.borrow_deps(),
                "borrow_deps disagrees about {name}?"
            );
        }
    }

    // `is_dbref` is `@FR-N-Shape`'s ONE open exception, and this test is what keeps it from
    // being forgotten rather than what excuses it: peeling the verb moves 102 corpus files and
    // breaks 12 guards, because at least thirteen callers read its blindness as a NULLABILITY
    // test.  When those callers are split, this test FLIPS — which is the signal to close the
    // exception in the verb's doc block and in types-history.md, not to delete the assertion.
    #[test]
    fn is_dbref_is_the_documented_exception_to_shape_agreement() {
        use crate::data::is_dbref;
        let opt_ref = Type::optional(Type::Reference(7, Deps::none()));
        assert!(
            !is_dbref(&opt_ref),
            "is_dbref still answers about the WRAPPER — if this now peels, the caller split \
             landed and the exception in its doc block and in types-history.md must close"
        );
        assert!(
            is_dbref(opt_ref.base()),
            "…and the shape answer a caller wanting it must spell for itself"
        );
    }

    // @PLN25 — the `τ?` former's invariants: idempotent (N-Idem), normalising over
    // non-values, renders as `τ?`, and peels back to its base.
    #[test]
    fn optional_is_idempotent_normalising_and_renders_with_question_mark() {
        let d = Data::new();
        let txt = Type::Text(Deps::none());
        let o = Type::optional(txt.clone());
        assert!(matches!(o, Type::Optional(_)));
        assert_eq!(o.name(&d), "text?"); // renders `τ?`
        assert!(o.peel_optional().1); // reads as optional
        assert_eq!(*o.base(), txt); // base is the wrapped type
        assert_eq!(Type::optional(o.clone()), o); // N-Idem: no Optional(Optional)
        assert_eq!(Type::optional(Type::Never), Type::Never); // normalise non-values
        assert_eq!(Type::optional(Type::Null), Type::Null);
        assert!(!txt.peel_optional().1); // a plain type is not optional
    }
}
