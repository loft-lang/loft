// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: a second compiled target, C
//! Rendering a value of a store as text in C — the `{v}` of a record or a vector, which the
//! interpreter writes with `ShowDb` (`src/database/format.rs`).  The emitter writes one
//! `loft_show{tp}` per type a program renders, with the type's field and variant names in
//! it; the runtime's `loft_show_*` helpers are the parts every type shares.
use super::{Cx, body::c_string};
use crate::data::Type;
use crate::database::{Field, Parts};
use std::fmt::Write as _;

impl Cx<'_> {
    /// Register type `tp` and every type its rendering reaches, or refuse a kind the C
    /// renderer does not write.
    pub(crate) fn show_type(&self, tp: u16) -> Result<(), String> {
        if tp <= 6 || self.show_types.borrow().contains(&tp) {
            return Ok(());
        }
        let t = self
            .stores
            .types
            .get(tp as usize)
            .ok_or("a format of an unknown type")?;
        self.show_types.borrow_mut().insert(tp);
        let r = match &t.parts {
            Parts::Enum(values) => values
                .iter()
                .filter(|(v, _)| *v != u16::MAX)
                .try_for_each(|(v, _)| self.show_type(*v)),
            // `@FR-F-Render-Refs` — a reference field's TARGET type is rendered too: a target the
            // value does not reach is written under `$refs` as a record of that type.
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                fields.iter().try_for_each(|f| {
                    self.show_type(f.content)?;
                    if self.is_reference_field(f) {
                        self.show_type(f.target)?;
                    }
                    Ok(())
                })
            }
            Parts::Vector(elem) => self.show_type(*elem),
            // `@FR-L-OutOfLine` — an out-of-line field renders as its content.
            Parts::ChildRec(c) if self.stores.child_rec_is_value(*c) => self.show_type(*c),
            Parts::Sorted(elem, _)
            | Parts::Hash(elem, _)
            | Parts::Index(elem, _)
            | Parts::Ordered(elem, _)
            | Parts::Array(elem)
            | Parts::Radix(elem, _)
            | Parts::Trie(elem, _) => {
                self.keys_of(tp);
                self.show_type(*elem)
            }
            Parts::Int(..) if t.is_function() => self.names_functions(tp),
            Parts::Byte(..)
            | Parts::Short(..)
            | Parts::ShortRaw(..)
            | Parts::Int(..)
            | Parts::IntRaw(..)
            | Parts::DbRef
            | Parts::ChildRec(_) => Ok(()),
            other @ Parts::Base => {
                let kind = format!("{other:?}");
                Err(format!(
                    "a format of a {}",
                    kind.split(['(', ' '])
                        .next()
                        .unwrap_or("value")
                        .to_lowercase()
                ))
            }
        };
        if r.is_err() {
            self.show_types.borrow_mut().remove(&tp);
        }
        r
    }

    /// `@FR-D-Function` — a body reads or writes a function value of type `tp` by its name: its
    /// row of the type table says the names.  The functions are the program's, which a hosted
    /// unit is compiled apart from, so there the interpreter runs the body.
    pub(crate) fn names_functions(&self, tp: u16) -> Result<(), String> {
        if self.open {
            return Err("a function named in data, which only the program knows".into());
        }
        self.name_types();
        self.describe_type(tp);
        // (Declared with the unit's types: the render that names it is written after them.)
        self.type_number(tp);
        Ok(())
    }

    /// The functions a text can name in a slot of type `tp`, in the type table.
    fn functions_of(&self, tp: u16) -> String {
        format!("loft_types[{}].fns", self.type_number(tp))
    }

    /// A stored `reference<T>` field whose target type is known — the field `loft_show_top`
    /// writes as a pointer (`@FR-F-Render-Ref`).
    fn is_reference_field(&self, f: &Field) -> bool {
        matches!(
            self.stores.types.get(f.content as usize).map(|t| &t.parts),
            Some(Parts::DbRef)
        ) && (f.target as usize) < self.stores.types.len()
            && f.target > 6
    }

    /// The call that renders a value of type `tp` held at `r` into `s` at the TOP of a render —
    /// through `loft_show_top` when the type can reach a stored reference
    /// (`@FR-F-Render-Ref`), so references become pointers and `$refs`; directly otherwise,
    /// which keeps every other render's output and code as they were.
    pub(crate) fn show_top_call(&self, tp: u16, s: &str, r: &str, fmt: &str) -> String {
        if self.stores.reaches_reference(tp, &mut Vec::new()) {
            format!("loft_show_top(cx, {s}, {}, {r}, {fmt})", self.show_fn(tp))
        } else {
            format!("{}(cx, {s}, {r}, {fmt}, 0)", self.show_fn(tp))
        }
    }

    /// The C function that renders a value of type `tp`.
    pub(crate) fn show_fn(&self, tp: u16) -> String {
        match tp {
            0 | 1 => "loft_show_long".into(),
            2 => "loft_show_single".into(),
            3 => "loft_show_float".into(),
            4 => "loft_show_bool".into(),
            5 => "loft_show_text".into(),
            6 => "loft_show_char".into(),
            _ => format!("loft_show{}", self.table_suffix(tp)),
        }
    }

    /// Every registered type's render function, and the field writer of every struct and
    /// variant among them.
    pub(crate) fn show_code(&self) -> String {
        let types = self.table_order(&self.show_types.borrow());
        let mut out = String::new();
        // `@FR-L-OutOfLine` — a program that renders an out-of-line child renders its chains
        // as a loop (`loft_show_run`): each type's body is `loft_show1_{tp}`, run by the loop
        // its `loft_show{tp}` holds.  Every other program's rendering is written as before.
        let chains = types.iter().any(|&tp| {
            matches!(self.stores.types[tp as usize].parts, Parts::ChildRec(c)
                if self.stores.child_rec_is_value(c))
        });
        // `@C177` — the overrides a DISPLAY render calls are declared ahead of the renders.
        for &tp in &types {
            if let Some(proto) = self.display_override_proto(tp) {
                out.push_str(&proto);
            }
        }
        for &tp in &types {
            // A split unit declares its types' numbers after these renders.
            if self.split_units.get() && self.stores.types[tp as usize].is_function() {
                let _ = writeln!(out, "extern const uint32_t {};", self.type_number(tp));
            }
            let sx = self.table_suffix(tp);
            let _ = writeln!(
                out,
                "static void loft_show{sx}(loft_cx *cx, loft_text *s, loft_ref r, int fmt, int ind);"
            );
            if chains {
                let _ = writeln!(
                    out,
                    "static void loft_show1_{sx}(loft_cx *cx, loft_text *s, loft_ref r, int fmt, int ind);"
                );
            }
        }
        for &tp in &types {
            let t = &self.stores.types[tp as usize];
            if let Parts::Struct(fields) | Parts::EnumValue(_, fields) = &t.parts {
                self.fields_fn(&mut out, tp, fields, chains);
            }
        }
        for &tp in &types {
            let sx = self.table_suffix(tp);
            let body = if chains {
                let _ = writeln!(
                    out,
                    "static void loft_show{sx}(loft_cx *cx, loft_text *s, loft_ref r, int fmt, int ind) {{\n    loft_show_run(cx, s, loft_show1_{sx}, r, fmt, ind);\n}}"
                );
                format!("loft_show1_{sx}")
            } else {
                format!("loft_show{sx}")
            };
            let _ = writeln!(
                out,
                "static void {body}(loft_cx *cx, loft_text *s, loft_ref r, int fmt, int ind) {{"
            );
            out.push_str("    if (r.rec == 0) { loft_push(cx, s, \"null\", 4); return; }\n");
            // `@C177`, `@FR-F-Mode` — DISPLAY renders a type with its own `operator to_text` by
            // it, at every depth; DATA (`fmt & 2`, `:j`) never does.
            if let Some(call) = self.display_override_call(tp) {
                out.push_str(&call);
            }
            // `@FR-F-Render-Ref` — a record's pointer is the path the walk wrote it at.
            if matches!(
                self.stores.types[tp as usize].parts,
                Parts::Struct(_) | Parts::EnumValue(..) | Parts::Enum(_)
            ) {
                out.push_str("    loft_rr_record(cx, r);\n");
            }
            self.show_body(&mut out, tp, chains);
            out.push_str("}\n");
        }
        out
    }

    /// `@C177` — the DISPLAY branch of `loft_show{tp}` when the type has its own
    /// `operator to_text`: the override's text, appended, and the render ends.  A nested value
    /// receives the empty spec and width 0 (the hole's spec shapes the rendering as a whole).  `None` for a
    /// type without one, and for an override whose calling shape this cannot make (a hidden
    /// parameter that is not its text work buffer).
    fn display_override_proto(&self, tp: u16) -> Option<String> {
        self.display_override_call(tp)?;
        let o = self
            .data
            .render_overrides()
            .into_iter()
            .find(|(t, _)| *t == tp)?
            .1;
        let def = self.data.def(o);
        let mut params = vec!["loft_cx *cx".to_string()];
        let mut visible = 0;
        for a in def.attributes() {
            if a.hidden {
                params.push("loft_text *".into());
            } else {
                params.push(
                    if visible == 0 && matches!(a.typedef.base(), Type::Enum(_, false, _)) {
                        "uint8_t".into()
                    } else if visible == 0 {
                        "loft_ref".into()
                    } else if visible == 1 {
                        "loft_str".into()
                    } else {
                        "int64_t".into()
                    },
                );
                visible += 1;
            }
        }
        Some(format!(
            "static loft_text {}({});\n",
            super::spell_twin(self.data, &crate::twins::TwinKey::plain(o)),
            params.join(", ")
        ))
    }

    fn display_override_call(&self, tp: u16) -> Option<String> {
        let o = self
            .data
            .render_overrides()
            .into_iter()
            .find(|(t, _)| *t == tp)?
            .1;
        let def = self.data.def(o);
        let mut args = vec!["cx".to_string()];
        let mut visible = 0;
        for a in def.attributes() {
            if !a.hidden {
                args.push(
                    if visible == 0 && matches!(a.typedef.base(), Type::Enum(_, false, _)) {
                        // A plain enum is a byte, not a record: its override takes the value.
                        "*loft_at(cx, loft_store_of(cx, r), r.rec, r.pos)".into()
                    } else if visible == 0 {
                        "r".into()
                    } else if visible == 1 {
                        "loft_lit(cx, \"\", 0)".into()
                    } else {
                        // `@FR-F-Spec` — a nested value's width is 0.
                        "INT64_C(0)".into()
                    },
                );
                visible += 1;
            } else if crate::native_gate::is_text_work_buffer(&a.typedef) {
                args.push("&w".into());
            } else {
                return None;
            }
        }
        Some(format!(
            "    if (!(fmt & 2)) {{\n        loft_text w = {{ 0, 0, 0 }};\n        loft_text t = {}({});\n        loft_format_text(cx, s, loft_view(cx, &t), INT64_C(0), 2, 32);\n        loft_text_free(cx, &t);\n        loft_text_free(cx, &w);\n        return;\n    }}\n",
            super::spell_twin(self.data, &crate::twins::TwinKey::plain(o)),
            args.join(", ")
        ))
    }

    /// `write_struct` over `fields`, for a type whose layout they are: `loft_showf<suffix>`,
    /// framed by the `complex` flag of the type the caller renders (a variant's fields are
    /// framed by its enum's).
    fn fields_fn(&self, out: &mut String, tp: u16, fields: &[Field], chains: bool) {
        let shown: Vec<&Field> = fields
            .iter()
            .enumerate()
            .filter(|(i, _)| Field::is_shown(fields, *i))
            .map(|(_, f)| f)
            .collect();
        // `@FR-F-Render` — a tuple is written `(a,b)`, its members by their place, where it is not
        // JSON: no names, and a function without one stays as `null`.
        let tuple = self.stores.types[tp as usize].is_tuple();
        let any = i32::from(!shown.is_empty()) | if tuple { 2 } else { 0 };
        let _ = writeln!(
            out,
            "static void loft_showf{}(loft_cx *cx, loft_text *s, loft_ref r, int fmt, int ind, int complex_type) {{",
            self.table_suffix(tp)
        );
        let _ = writeln!(
            out,
            "    int c = loft_show_open(cx, s, fmt, ind, complex_type, {any});"
        );
        // A field holding a function without a name is left out (`@FR-D-Function`), so which
        // field is the first is known only at the render.
        let is_function = |f: &Field| self.stores.types[f.content as usize].is_function();
        let may_skip = shown.iter().any(|f| is_function(f));
        if may_skip {
            out.push_str("    int first = 1;\n");
        }
        for (i, f) in shown.iter().enumerate() {
            if is_function(f) {
                let _ = writeln!(
                    out,
                    "    if ({}!loft_fn_nameless(cx, loft_field(cx, r, {}), {})) {{",
                    if tuple { "!(fmt & 2) || " } else { "" },
                    f.position,
                    self.functions_of(f.content)
                );
            }
            if may_skip {
                out.push_str(
                    "    if (!first) loft_show_sep(cx, s, fmt, ind, c);\n    first = 0;\n",
                );
            } else if i > 0 {
                out.push_str("    loft_show_sep(cx, s, fmt, ind, c);\n");
            }
            let _ = writeln!(
                out,
                "    {}loft_show_name(cx, s, fmt, {});",
                if tuple { "if (fmt & 2) " } else { "" },
                c_string(&f.name)
            );
            // `@FR-F-Render-Ref` — the field's name is its segment of the reference-render path
            // (a no-op outside `loft_show_top`).
            let _ = writeln!(out, "    loft_rr_push(cx, {});", c_string(&f.name));
            // The last field's child is the tail of a chain, left for the loop (which takes
            // the path along and pops it).
            if chains
                && i + 1 == shown.len()
                && let Parts::ChildRec(c) = self.stores.types[f.content as usize].parts
                && self.stores.child_rec_is_value(c)
            {
                let csx = self.table_suffix(c);
                let _ = writeln!(
                    out,
                    "    loft_show_tail(cx, s, loft_show1_{csx}, loft_ref_from_child_rec(cx, loft_field(cx, r, {})), ind + 1);",
                    f.position
                );
                continue;
            }
            if self.is_reference_field(f) {
                let _ = writeln!(
                    out,
                    "    loft_show_ref_field(cx, s, loft_field(cx, r, {}), fmt, ind + 1, {});",
                    f.position,
                    self.show_fn(f.target)
                );
            } else {
                let _ = writeln!(
                    out,
                    "    {}(cx, s, loft_field(cx, r, {}), fmt, ind + 1);",
                    self.show_fn(f.content),
                    f.position
                );
            }
            out.push_str("    loft_rr_pop(cx);\n");
            if is_function(f) {
                out.push_str("    }\n");
            }
        }
        let _ = writeln!(out, "    loft_show_close(cx, s, fmt, ind, c, {any});\n}}");
    }

    fn show_body(&self, out: &mut String, tp: u16, chains: bool) {
        // A variant's JSON wrapper closes after a pending chain (`loft_show_brace`).
        let brace = if chains {
            "loft_show_brace(cx, s);"
        } else {
            "loft_push_char(cx, s, '}');"
        };
        let t = &self.stores.types[tp as usize];
        if t.is_function() {
            let _ = writeln!(
                out,
                "    (void) fmt; (void) ind;\n    loft_show_function(cx, s, r, {});",
                self.functions_of(tp)
            );
            return;
        }
        if let Some(call) = scalar_show(&t.parts) {
            let _ = writeln!(out, "    (void) fmt; (void) ind;\n    {call}");
            return;
        }
        let complex = i32::from(t.is_complex());
        let fx = self.table_suffix(tp);
        match &t.parts {
            Parts::Struct(_) => {
                let _ = writeln!(out, "    loft_showf{fx}(cx, s, r, fmt, ind, {complex});");
            }
            // `@FR-F-Render` — a variant held as itself is named as its enum names it, `V {…}`.
            Parts::EnumValue(..) => {
                let open = c_string(&format!("{{\"{}\":", t.name));
                let named = c_string(&format!("{} ", t.name));
                let _ = writeln!(
                    out,
                    "    if (fmt & 2) {{ loft_push_cstr(cx, s, {open}); loft_showf{fx}(cx, s, r, fmt, ind, {complex}); {brace} }}\n    else {{ loft_push_cstr(cx, s, {named}); loft_showf{fx}(cx, s, r, fmt, ind, {complex}); }}"
                );
            }
            Parts::Enum(values) => self.enum_body(out, &t.name, values, complex, brace),
            Parts::Hash(elem, _)
            | Parts::Index(elem, _)
            | Parts::Ordered(elem, _)
            | Parts::Array(elem)
            | Parts::Radix(elem, _)
            | Parts::Trie(elem, _) => {
                // A hash renders in key order (`hash::records_sorted`); an index, a spatial, a
                // trie, an ordered and an array in their own.
                let e = &self.stores.types[*elem as usize];
                let (keys, n) = self.keys_of(tp);
                let _ = writeln!(
                    out,
                    "    loft_show_keyed(cx, s, r, fmt, ind, {}, {keys}, {n}, {}, {}, {});",
                    match t.parts {
                        Parts::Hash(..) => 1,
                        Parts::Index(..) => 2,
                        Parts::Radix(..) | Parts::Trie(..) => 3,
                        _ => 0,
                    },
                    i32::from(e.is_complex()),
                    i32::from(matches!(e.parts, Parts::Struct(_) | Parts::EnumValue(..))),
                    self.show_fn(*elem)
                );
            }
            Parts::Vector(elem) | Parts::Sorted(elem, _) => {
                let e = &self.stores.types[*elem as usize];
                let _ = writeln!(
                    out,
                    "    if (loft_vec_absent(cx, r)) {{ loft_push(cx, s, \"null\", 4); return; }}\n    loft_show_list(cx, s, r, fmt, ind, {}, {}, {}, {});",
                    self.stores.size(*elem),
                    i32::from(e.is_complex()),
                    i32::from(matches!(e.parts, Parts::Struct(_) | Parts::EnumValue(..))),
                    self.show_fn(*elem)
                );
            }
            Parts::DbRef => {
                out.push_str("    (void) fmt; (void) ind;\n    loft_show_dbref(cx, s, r);\n")
            }
            Parts::ChildRec(c) if self.stores.child_rec_is_value(*c) => {
                let _ = writeln!(
                    out,
                    "    {}(cx, s, loft_ref_from_child_rec(cx, r), fmt, ind);",
                    self.show_fn(*c)
                );
            }
            _ => out.push_str("    (void) fmt; (void) ind;\n    loft_show_child(cx, s, r);\n"),
        }
    }

    /// An enum: its variant's name (and fields), or for a `__nullable<S>` the dense value
    /// its `Some` variant carries.
    fn enum_body(
        &self,
        out: &mut String,
        name: &str,
        values: &[(u16, String)],
        complex: i32,
        brace: &str,
    ) {
        // A `JsonValue` in a JSON format is the JSON it holds (`ShowDb::write_jsonvalue`), at the
        // indent of the value around it; plainly it renders as any other enum.
        if name == "JsonValue" {
            out.push_str("    if (fmt & 2) { loft_jv_render(cx, s, r, fmt & 1, ind); return; }\n");
        }
        if name.starts_with("__nullable<") {
            // A present element renders as the dense value its `Some` variant carries.
            out.push_str("    switch (*loft_at(cx, loft_store_of(cx, r), r.rec, r.pos)) {\n");
            for (i, (vtp, _)) in values.iter().enumerate() {
                if let Some(Parts::EnumValue(_, st)) =
                    self.stores.types.get(*vtp as usize).map(|t| &t.parts)
                    && let Some(pf) = st.iter().find(|f| f.name == "payload")
                {
                    let _ = writeln!(
                        out,
                        "    case {}: {}(cx, s, loft_field(cx, r, {}), fmt, ind); return;",
                        i + 1,
                        self.show_fn(pf.content),
                        pf.position
                    );
                }
            }
            out.push_str(
                "    case 0: loft_push(cx, s, \"null\", 4); return;\n    default: return;\n    }\n",
            );
            return;
        }
        out.push_str("    uint8_t v = *loft_at(cx, loft_store_of(cx, r), r.rec, r.pos);\n");
        out.push_str("    switch (v) {\n");
        for (i, (vtp, name)) in values.iter().enumerate() {
            let payload = matches!(
                self.stores.types.get(*vtp as usize).map(|t| &t.parts),
                Some(Parts::EnumValue(..))
            );
            let json_open = c_string(&format!("{{\"{name}\":"));
            let vx = self.table_suffix(*vtp);
            let body = if payload {
                format!("loft_showf{vx}(cx, s, r, fmt, ind, {complex});")
            } else {
                "loft_push(cx, s, \"{}\", 2);".into()
            };
            let plain = if payload {
                format!(
                    " loft_push_char(cx, s, ' '); loft_showf{vx}(cx, s, r, fmt, ind, {complex});"
                )
            } else {
                String::new()
            };
            let _ = writeln!(
                out,
                "    case {}:\n        if (fmt & 2) {{ loft_push_cstr(cx, s, {json_open}); {body} {brace} }}\n        else {{ loft_push_cstr(cx, s, {});{plain} }}\n        return;",
                i + 1,
                c_string(name)
            );
        }
        out.push_str("    default:\n        loft_push_cstr(cx, s, (fmt & 2) || v == 0 || v == 255 ? \"null\" : \"?\");\n    }\n");
    }
}

/// The C call that renders a scalar field of `parts`, or `None` for any other type.
fn scalar_show(parts: &Parts) -> Option<String> {
    Some(match parts {
        Parts::Byte(min, n) => format!("loft_show_byte(cx, s, r, {min}, {});", i32::from(*n)),
        Parts::Short(min, n) => format!("loft_show_short(cx, s, r, {min}, {});", i32::from(*n)),
        Parts::ShortRaw(min, n) => {
            format!("loft_show_short_raw(cx, s, r, {min}, {});", i32::from(*n))
        }
        Parts::Int(_, n) => format!("loft_show_int4(cx, s, r, {});", i32::from(*n)),
        Parts::IntRaw(_, n) => format!("loft_show_int_raw(cx, s, r, {});", i32::from(*n)),
        _ => return None,
    })
}
