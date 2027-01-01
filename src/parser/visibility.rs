// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! Visibility across files (`@FR-F-Visible`, @C140): the one check for a use outside the
//! declaring file, the name-only types that cannot be built elsewhere, and the program types
//! that shadow a standard-library name (@C101).

use super::{Data, DefType, Level, Parser, Type, diagnostic_format};

impl Parser {
    /// One `[visibility]` census line for [`Self::check_visibility`]: the use, its kind and item,
    /// and the declaration a rewrite starts from — the struct's or the variant's own for a field,
    /// the owning type's for a literal or a variant.  Paths canonical, so a census run from any
    /// directory names the same file.
    pub(super) fn print_census_site(&self, kind: &str, d_nr: u32, f_nr: usize) {
        let def = self.data.def(d_nr);
        let owner = if matches!(def.def_type, DefType::EnumValue) && def.parent != u32::MAX {
            self.data.def(def.parent)
        } else {
            def
        };
        let item = def
            .attributes
            .get(f_nr)
            .map_or_else(|| def.name.clone(), |a| format!("{}.{}", def.name, a.name));
        let at = if f_nr == usize::MAX {
            &owner.position
        } else {
            &def.position
        };
        let canon = |f: &str| {
            let path = crate::file_access::PathText::host(f);
            crate::file_access::canonical(&path).map_or_else(|| f.to_string(), |p| p.native())
        };
        let here = self.lexer.pos();
        eprintln!(
            "[visibility] {}:{} {kind} {item} — declared in {}:{}",
            canon(&here.file),
            here.line,
            canon(&owner.position.file),
            at.line
        );
    }

    /// The name a diagnostic gives the file `file` declares in — its last path part without the
    /// `.loft`, which is what a program qualifies it by.
    pub(super) fn library_of(file: &str) -> String {
        let path = crate::file_access::PathText::host(file);
        let last = path.parts().last().map_or("", String::as_str);
        last.rsplit_once('.')
            .map_or(last, |(stem, _)| stem)
            .to_string()
    }

    /// @PLN187 (@C140, @FR-F-Visible) — the one visibility check for a use, OUTSIDE its declaring file, of a
    /// struct or variant field (`field`: a read or a write; `literal-field`, `pattern-field`,
    /// `key`), of a struct literal (`literal`) and of an enum variant (`variant`, built or
    /// matched).  `d_nr` is the struct or the variant; `f_nr` its field, or `usize::MAX` for the
    /// type itself.  A use that lacks its `pub` is:
    ///
    /// * printed under `LOFT_TRACE_VISIBILITY=1` — the census (`scripts/pub_census.sh`), so the
    ///   census lists exactly what is still missing and is empty once everything is migrated;
    /// * refused — the rule, with the item, its file and the cure.
    ///
    /// Building a type that is not `pub` at all is [`Self::refuse_building_a_name_only_type`]'s.
    pub(crate) fn check_visibility(&mut self, kind: &str, d_nr: u32, f_nr: usize) {
        let trace = crate::env_once!(std::env::var_os("LOFT_TRACE_VISIBILITY").is_some());
        // The link a version of a function starts with names its caller's field: no line of the
        // file does.
        if self.first_pass
            || d_nr >= self.data.definitions()
            || self.version_links_at == Some(*self.lexer.peek_pos())
        {
            return;
        }
        let def = self.data.def(d_nr);
        // A variant's fields and name are its enum's: the enum's file is the one that decides.
        let owner_nr = if matches!(def.def_type, DefType::EnumValue) && def.parent != u32::MAX {
            def.parent
        } else {
            d_nr
        };
        // A generic instance's visibility is its template's.
        let owner = self.data.def(self.data.visibility_def(owner_nr));
        if owner.source == self.data.source
            || owner.position.file == self.lexer.pos().file
            || owner.name.starts_with("__")
            || self.data.is_importer_type(owner_nr, self.data.source)
            || self
                .data
                .shares_internals(&owner.position.file, &self.lexer.pos().file)
            || (kind.starts_with("literal") && self.lexer.pos().line <= self.own_lines)
        {
            return;
        }
        let attr = def.attributes.get(f_nr);
        // A METHOD is stored as a `Routine` member: its visibility is its function's `pub`.
        if attr.is_some_and(|a| {
            a.label().starts_with("__") || a.hidden || matches!(a.typedef.base(), Type::Routine(_))
        }) {
            return;
        }
        // An enum's members are its VALUES (`Format.NotExists`): using one is using a variant.
        let kind = if matches!(def.def_type, DefType::Enum) && attr.is_some() {
            "variant"
        } else {
            kind
        };
        let lib = Self::library_of(&owner.position.file);
        // The type as the reader writes it: a generic type's instance is its template applied
        // to its arguments (`Q<integer>`), where its def name is the instance's KEY (which
        // carries a width, and a library's template its library).
        let shown = Type::Reference(d_nr, crate::data::Deps::none()).source_name(&self.data);
        let (why, fix) = match (kind, attr) {
            // A struct literal with a private field is refused once, by the literal itself: the
            // type is name-only (`refuse_building_a_name_only_type`) or the `literal` arm names
            // the field.  A variant literal has no such refusal when its enum is `pub`, so its
            // fields keep theirs; the census trace keeps every site.
            ("literal-field", Some(a))
                if !a.pub_field && !trace && !matches!(def.def_type, DefType::EnumValue) =>
            {
                return;
            }
            ("field" | "literal-field" | "pattern-field" | "key", Some(a)) if !a.pub_field => (
                format!("field `{}` of `{shown}` is not `pub` in `{lib}`", a.name),
                format!("declare it `pub {}` in `{lib}`", a.name),
            ),
            ("literal", _) if !owner.pub_visible => {
                if !trace {
                    return; // `refuse_building_a_name_only_type` refuses it
                }
                (
                    format!("`{}` is not `pub` in `{lib}`", owner.name),
                    format!("declare it `pub` in `{lib}`"),
                )
            }
            ("literal", _) => {
                let Some(private) = def.attributes.iter().find(|a| {
                    !a.pub_field
                        && !a.hidden
                        && !a.label().starts_with("__")
                        && a.name != "enum"
                        && !matches!(a.typedef.base(), Type::Routine(_))
                }) else {
                    return;
                };
                (
                    format!(
                        "`{shown}` cannot be built outside `{lib}`: its field `{}` is not `pub`",
                        private.name
                    ),
                    format!(
                        "declare every field of `{shown}` `pub` in `{lib}`, or build it with \
                         `{lib}`'s functions"
                    ),
                )
            }
            ("variant", _) if !owner.pub_visible => {
                // `E.V` reaches here with the ENUM's definition and the variant's attribute
                // index, the bare `V` with the variant's own definition: name the variant either
                // way (it once read "`VeMood` is a variant of `VeMood`").
                let variant =
                    if !matches!(def.def_type, DefType::EnumValue) && f_nr < def.attributes.len() {
                        def.attributes[f_nr].name.clone()
                    } else {
                        def.name.clone()
                    };
                (
                    format!(
                        "`{variant}` is a variant of `{}`, which is not `pub` in `{lib}`",
                        owner.name
                    ),
                    format!("declare `pub enum {}` in `{lib}`", owner.name),
                )
            }
            _ => return,
        };
        if trace {
            self.print_census_site(kind, d_nr, f_nr);
        }
        diagnostic!(self.lexer, Level::Error, "{why}.\n  fix: {fix}");
    }

    /// `@FR-Op-Name`, @C176 — an `operator` definition is keyed by its form behind a
    /// `#` (`Data::op_key`) and reached only through the form, so a written call `a.plus(b)` /
    /// `plus(a, b)` / `x.to_text()` finds no method of that name.  When `receiver`'s type HAS
    /// the operator, this is the refusal to say instead of "unknown": the form to write.
    /// `None` when `name` is no form or the type has no operator of it — the caller's own
    /// message stands, since a name with no operator behind it is simply unknown.  Answers the
    /// refusal and the operator, which the caller goes on typing the call as: one refusal,
    /// never a cascade about the value it would have answered.
    pub(super) fn operator_called_by_name(
        &self,
        name: &str,
        receiver: &Type,
    ) -> Option<(String, u32)> {
        // `@FR-Op-Hook` — `OpDrop` / `OpCopy` are the hooks' old names: a call of one reaches
        // no definition any more and is told what the hook is.
        let name = match name {
            "OpDrop" => "drop",
            "OpCopy" => "copy",
            n => n,
        };
        if !Data::is_operator_form_name(name) || name == "next" {
            return None;
        }
        let d = self.data.find_op_method(u16::MAX, name, receiver);
        if d == u32::MAX || !self.data.def(d).operator_form() {
            return None;
        }
        Some((self.operator_by_name_message(name, Some(d)), d))
    }

    /// `@FR-I-Cursor` (@PLN236 C10) — the step a cursor of type `tp` takes: its `operator next`,
    /// or, for a generic's type variable, the stub of its bound's `operator next`.  `next(x)`
    /// and `x.next()` are THE step form — `next` has no symbol, `for` is the walk — so they
    /// are not refused as calls by name (`@FR-Op-Name`).  `None`: `tp` is no cursor.
    pub(super) fn cursor_step(&self, tp: &Type) -> Option<u32> {
        let key = Data::op_key("next");
        if let Type::Reference(tv, _) = tp.base()
            && self.data.is_type_var_placeholder(*tv)
        {
            if !self.has_bound_for_method(&key, *tv, None) {
                return None;
            }
            let stub = self.data.def_nr(&self.data.method_key(*tv, &key, 1));
            return (stub != u32::MAX).then_some(stub);
        }
        let d = self.data.find_op_method(u16::MAX, "next", tp);
        (d != u32::MAX && self.data.def(d).operator_form()).then_some(d)
    }

    /// `@FR-I-Cursor` (C23-R9) — does a value of type `tp` step: a generator, or a type with
    /// `operator next` (a generic's bound that declares it included)?
    pub(super) fn is_cursor(&self, tp: &Type) -> bool {
        matches!(tp.peel_link().base(), Type::Iterator(..)) || self.cursor_step(tp).is_some()
    }

    /// `@FR-I-Cursor`, `@FR-Op-Name` (C23-R9) — a cursor's step is `#next` after the place
    /// that holds it (`c#next`, `h.g#next`, `v[i]#next`): `next(c)` and `c.next()` are refused,
    /// on a type's `operator next` and on a generator alike, so the step has one spelling.
    /// `receiver` is the call's cursor argument, `at` where `next` is written, and `method`
    /// says the call was spelled `c.next()`.  The caller still types the call as the step, so
    /// this refusal is the one thing said.  The edit is offered for `c.next()` on any receiver
    /// and for `next(c)` on a variable; `loft fix` checks the text it replaces and the program
    /// it makes, so another spacing, or a receiver that is no place, is left alone.
    pub(super) fn refuse_step_by_name(
        &mut self,
        receiver: &crate::data::Value,
        at: &crate::lexer::Position,
        method: bool,
    ) {
        if self.first_pass {
            return;
        }
        let name = match receiver {
            crate::data::Value::Var(v) => Some(self.vars.written_name(*v).to_string()),
            _ => None,
        };
        let shown = name.as_deref().unwrap_or("…");
        let written = if method {
            format!("{shown}.next()")
        } else {
            format!("next({shown})")
        };
        diagnostic_at!(
            self.lexer,
            at,
            Level::Error,
            code = "step-written-as-call",
            "`{written}` is not the step: a cursor steps with `#next` after the place that holds \
             it, `{shown}#next`"
        );
        let width = |s: &str| u32::try_from(s.chars().count()).unwrap_or(0);
        let edit = if method {
            // `….next()` → `…#next`: the `.next()` that `at` starts one past.
            Some(crate::diagnostics::Edit {
                line: at.line,
                col: at.pos.saturating_sub(1),
                len: width(".next()"),
                text: "#next".to_string(),
            })
        } else {
            name.as_ref().map(|n| crate::diagnostics::Edit {
                line: at.line,
                col: at.pos,
                len: width(&written),
                text: format!("{n}#next"),
            })
        };
        self.lexer.fix_last(crate::diagnostics::Fix {
            kind: if edit.is_some() {
                crate::diagnostics::FixKind::Mechanical
            } else {
                crate::diagnostics::FixKind::Conditional
            },
            title: "step the cursor with `#next`".to_string(),
            condition: edit
                .is_none()
                .then(|| "write `#next` after the place `next(…)` was given".to_string()),
            edit,
            concept: "custom iterators",
            concept_ref: "@F32",
        });
    }

    /// The form a program writes for the operator `name` (`@FR-Op-Name`): `a + b` for `plus`,
    /// `x as Money` for `to_money` — `d` is the operator definition when known, a conversion
    /// naming its target type.  `None` for a hook, which has no form to write.
    pub(super) fn operator_form_written(&self, name: &str, d: Option<u32>) -> Option<String> {
        Some(match name {
            "plus" => "a + b".to_string(),
            "minus" => "a - b".to_string(),
            "times" => "a * b".to_string(),
            "divided_by" => "a / b".to_string(),
            "remainder" => "a % b".to_string(),
            "negate" => "-a".to_string(),
            "compare" => "a <=> b".to_string(),
            "next" => "for x in it { … }".to_string(),
            "to_text" => "x as text".to_string(),
            n if n == "drop" || n == "copy" || n == "lit" || n.starts_with("hole_") => {
                return None;
            }
            _ => format!(
                "x as {}",
                d.map_or_else(
                    || "…".to_string(),
                    |d| self.data.def(d).returned().base().source_name(&self.data)
                )
            ),
        })
    }

    /// The refusal of a call by name of the operator form `name`, naming the form to write;
    /// `d` is the operator definition when known (a conversion names its target type).
    pub(super) fn operator_by_name_message(&self, name: &str, d: Option<u32>) -> String {
        if let Some(form) = self.operator_form_written(name, d) {
            return format!(
                "`{name}` is an `operator` definition and is not called by name — write `{form}`"
            );
        }
        // `@FR-Op-Hook` — a hook has no form to write: the compiler calls it on its own.
        match name {
            "drop" => "`drop` is an `operator` the compiler runs when the value's owner \
                       ends, and is not called by name"
                .to_string(),
            "copy" => "`copy` is an `operator` the compiler runs on the new value a copy \
                       makes, and is not called by name"
                .to_string(),
            n => format!(
                "`{n}` is an `operator` a format string reaches with each piece it builds, \
                 and is not called by name — write the format string"
            ),
        }
    }

    /// @FR-F-Surface (loft#2115) — a METHOD its library declares without `pub` is not on the
    /// library's surface, so a call from outside its file reaches it by neither spelling:
    /// `x.m(…)`, which finds it in the receiver type's attribute table (every method of the
    /// type is there once its package is loaded, by any `use` or by a trigger), nor
    /// `lib::m(x)`, which [`crate::data::Data::qualified_refusal`] asks by NAME while a method
    /// is keyed by its receiver.  `d_nr` is the definition the call SELECTED — a generic
    /// method's template, before it is instantiated, because an instance is minted where it is
    /// first called and carries no `pub` of its own.  The stdlib, the caller's own file and
    /// source, and a synthesised dispatcher are not judged.
    pub(super) fn refuse_unpublished_method(&mut self, d_nr: u32, qualified: bool) {
        if self.first_pass || self.default || d_nr >= self.data.definitions() {
            return;
        }
        let def = self.data.def(d_nr);
        if def.pub_visible
            || def.synthetic.is_some()
            || !matches!(def.def_type, DefType::Function | DefType::Generic)
            || def.source == crate::data::STD_SOURCE
            || def.source == self.data.source
            || def.position.file == self.lexer.pos().file
            || self
                .data
                .shares_internals(&def.position.file, &self.lexer.pos().file)
        {
            return;
        }
        let Some(key) = crate::data::Data::split_key(&def.name)
            .filter(|k| k.kind == crate::data::KeyKind::Method)
        else {
            return;
        };
        let name = key.rest.to_string();
        let lib = Self::library_of(&def.position.file);
        let spelling = if qualified {
            format!("`{lib}::{name}`")
        } else {
            format!("`.{name}(…)`")
        };
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{name}` is not `pub` in `{lib}`, so {spelling} cannot reach it: a library's \
             surface is its `pub` items.\n  fix: declare it `pub` in `{lib}`, or use \
             something `{lib}` does publish"
        );
    }

    /// @PLN187 (@C140, @FR-F-Visible) — a type that is NAME ONLY outside its file (not `pub`, but named by a
    /// `pub` signature there) can be named, passed and stored there, never BUILT: a literal of it
    /// outside its file is refused.  Building a non-`pub` type was refused before name-only
    /// types existed, through the name itself; this keeps that refusal now the name is reachable.
    /// The standard library's types are left to its migration (@PLN187 step 4).
    pub(crate) fn refuse_building_a_name_only_type(&mut self, td_nr: u32) {
        if self.first_pass || td_nr >= self.data.definitions() {
            return;
        }
        let def = self.data.def(td_nr);
        let owner_nr = self.data.visibility_def(
            if matches!(def.def_type, DefType::EnumValue) && def.parent != u32::MAX {
                def.parent
            } else {
                td_nr
            },
        );
        let owner = self.data.def(owner_nr);
        if owner.source == self.data.source
            || owner.source == crate::data::STD_SOURCE
            || self.lexer.pos().line <= self.own_lines
            || owner.position.file == self.lexer.pos().file
            || owner.pub_visible
            || !self.data.is_name_only(owner_nr)
            || self
                .data
                .shares_internals(&owner.position.file, &self.lexer.pos().file)
        {
            return;
        }
        let lib = Self::library_of(&owner.position.file);
        let name = owner.name.clone();
        diagnostic!(
            self.lexer,
            Level::Error,
            "`{name}` is not `pub` in `{lib}`, so it cannot be built outside that file: `{lib}` \
             only lets its `pub` functions hand it out.\n  fix: build it with `{lib}`'s \
             functions, or declare it `pub` in `{lib}`"
        );
    }

    /// @C101 — a type of a program or a library that shares a standard-library name (a type's,
    /// a constant's: `enum E`) shadows it wherever it is written, above its declaration too.  Pass 1 resolves a name it has not seen
    /// declared yet: an unknown one gets a forward-reference stub its declaration adopts, but a
    /// stdlib name is found, so everything written above the program's own `struct File` bound
    /// to the stdlib's (loft#1882).  Before pass 1 reads a file, each type it declares
    /// that would shadow a prelude type gets that stub in the file's own namespace — the lookup
    /// asks the file before the stdlib — so the declaration adopts it like any forward reference.
    pub(super) fn claim_declared_type_names(&mut self, file: &str) {
        if !self.declares() || self.default || self.data.source == crate::data::STD_SOURCE {
            return;
        }
        let src = self
            .lexer
            .source_text(file)
            .map_or_else(|| self.read_source(file), str::to_string);
        // `@FR-F-Hide` — what the file declares wins over what a `use lib::*` brings in.
        if src.contains("::*") || self.data.has_wildcard(self.data.source) {
            let own = crate::libscan::scan_own_names(&src);
            self.data.claim_own_names(self.data.source, &own);
        }
        for name in crate::libscan::scan_type_declarations(&src) {
            if self.prelude_shadowed(&name) {
                self.data.add_def(&name, self.lexer.pos(), DefType::Unknown);
            }
        }
    }

    /// `@FR-F-Hide` (@C98) — one advice for each name of a file that hides what a wildcard
    /// import brings in, at the file's own definition; `LOFT_NO_HIDES_IMPORT` silences it.
    pub(super) fn advise_hidden_imports(&mut self) {
        if std::env::var_os("LOFT_NO_HIDES_IMPORT").is_some() {
            return;
        }
        for (d, name, libs) in self.data.hidden_by_file() {
            let uses: Vec<String> = libs.iter().map(|(q, _)| format!("`use {q}::*`")).collect();
            let reached: Vec<String> = libs
                .iter()
                .filter(|(_, writable)| *writable)
                .map(|(q, _)| format!("`{q}::{name}`"))
                .collect();
            let way = if reached.len() == libs.len() {
                format!("write {} for that one", reached.join(" or "))
            } else {
                "give this one another name to reach both".to_string()
            };
            let pos = *self.data.def(d).position();
            self.lexer.pos_diagnostic_coded(
                Level::Advice,
                &pos,
                "hides-import",
                &format!(
                    "`{name}` hides the `{name}` that {} brings in: {way}",
                    uses.join(" and ")
                ),
            );
        }
    }
}
