// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: a second compiled target, C
//! `T.parse(text)` in C — `Stores::record_from_text`.  The runtime's walk (`loft_parse.h`)
//! reads what each type accepts and what an absent value leaves from `loft_ptypes`, a row per
//! type the parse reaches, written here from the program's own type table: a record's fields
//! with their names, nullability and declared defaults, an enum's variants, a narrow integer's
//! encoding, a collection's content.
use super::{Cx, body::c_string};
use crate::database::Parts;
use crate::keys::Content;
use std::fmt::Write as _;

impl Cx<'_> {
    /// Register type `tp` and every type a parse of it reaches, or refuse a kind the C walk does
    /// not read.
    pub(crate) fn parse_type(&self, tp: u16) -> Result<(), String> {
        if self.parse_types.borrow().contains(&tp) {
            return Ok(());
        }
        let t = self
            .stores
            .types
            .get(tp as usize)
            .ok_or("a parse of a type not laid out")?;
        self.parse_types.borrow_mut().insert(tp);
        // `loft_parse_types` names the type table, which then exists.
        self.name_types();
        if tp <= 6 {
            return Ok(());
        }
        if t.is_function() {
            return self.names_functions(tp);
        }
        match &t.parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                // A linked group's members are filed together (`parse_group`), each of a kind
                // a group carries.
                for (i, f) in fields.iter().enumerate() {
                    if f.other_indexes().is_empty() {
                        continue;
                    }
                    let fld = u16::try_from(i).map_err(|_| "a record too wide")?;
                    self.member_row(f.position, f.content)?;
                    for (pos, mtp) in self.group_siblings(tp, fld) {
                        self.member_row(pos, mtp)?;
                    }
                }
                if !self.stores.zero_default(tp) {
                    self.default_image(tp);
                }
                // `@FR-F-Read-Ref` — a reference field's target type is read too: a `$refs`
                // entry is built as a record of it.
                fields.iter().try_for_each(|f| {
                    self.parse_type(f.content)?;
                    if self.reference_target(f).is_some() {
                        self.parse_type(f.target)?;
                    }
                    Ok(())
                })
            }
            Parts::Vector(c) => self.parse_type(*c),
            // `@FR-L-OutOfLine` — an out-of-line field reads its content's value.
            Parts::ChildRec(c) if self.stores.child_rec_is_value(*c) => {
                self.name_types();
                self.describe_type(*c);
                self.parse_type(*c)
            }
            Parts::Enum(values) => {
                self.enum_names(tp);
                values
                    .iter()
                    .filter(|(v, _)| *v != u16::MAX)
                    .try_for_each(|(v, _)| self.parse_type(*v))
            }
            // A keyed collection: each element is filed under its key as it is read, and a
            // displaced one is released through the type table.
            Parts::Hash(c, _)
            | Parts::Sorted(c, _)
            | Parts::Index(c, _)
            | Parts::Ordered(c, _)
            | Parts::Radix(c, _)
            | Parts::Trie(c, _)
            | Parts::Array(c) => {
                self.keys_of(tp);
                self.name_types();
                self.describe_type(*c);
                self.parse_type(*c)
            }
            Parts::Byte(..)
            | Parts::Short(..)
            | Parts::ShortRaw(..)
            | Parts::Int(..)
            | Parts::IntRaw(..)
            | Parts::DbRef
            | Parts::ChildRec(_)
            | Parts::Base => Ok(()),
        }
    }

    /// The record type a stored `reference<T>` field names, when it is one this parse can build
    /// (`@FR-F-Read-Ref`); `None` for any other field.
    fn reference_target(&self, f: &crate::database::Field) -> Option<u16> {
        let is_ref = matches!(
            self.stores.types.get(f.content as usize).map(|t| &t.parts),
            Some(Parts::DbRef)
        );
        let target_is_record = matches!(
            self.stores.types.get(f.target as usize).map(|t| &t.parts),
            Some(Parts::Struct(_) | Parts::EnumValue(..))
        );
        (is_ref && target_is_record).then_some(f.target)
    }

    /// A record's row (a struct or an enum's variant): its field table `loft_pf{tp}`, written
    /// into `out`, and the row's members.
    fn record_row(&self, out: &mut String, tp: u16, fields: &[crate::database::Field]) -> String {
        let mut field_rows = Vec::new();
        for (i, f) in fields.iter().enumerate() {
            field_rows.push(self.parse_field(f, &self.parse_group(out, tp, i)));
        }
        let _ = writeln!(
            out,
            "static const loft_pfield loft_pf{tp}[] = {{ {} }};",
            if field_rows.is_empty() {
                "{ \"\", 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0 }".to_string()
            } else {
                field_rows.join(", ")
            }
        );
        let zero = self.stores.zero_default(tp);
        let prefill = if zero {
            String::new()
        } else {
            format!(", .prefill = {}", self.default_image(tp).0)
        };
        format!(
            ".kind = LOFT_P_RECORD, .n = {}, .fields = loft_pf{tp}, .variant = {}, .zero_default = {}{prefill}",
            fields.len(),
            u8::from(matches!(
                self.stores.types[tp as usize].parts,
                Parts::EnumValue(..)
            )),
            u8::from(zero)
        )
    }

    /// `@FR-F-Read-Ref` — the row's `.refs` member for a type a value of which can hold a
    /// stored reference (its parse reads pointers, `$refs` and `$value`); empty otherwise.
    fn refs_flag(&self, tp: u16) -> &'static str {
        if tp > 6 && self.stores.reaches_reference(tp, &mut Vec::new()) {
            ", .refs = 1"
        } else {
            ""
        }
    }

    /// The row's `.owes` member for a type a value of which can hold a field with a computed
    /// default (a read of it owes the drain the ones the text leaves out); empty otherwise.
    fn owes_flag(&self, tp: u16) -> &'static str {
        if tp > 6 && self.stores.leaves_computed(tp) {
            ", .owes = 1"
        } else {
            ""
        }
    }

    /// A synthetic `__nullable<S>` (`Data::nullable_enum_for`): its `Some` variant's value and
    /// the type and position of that variant's `payload` field, which a present object is
    /// read into (`walk_parsed_into`'s @PLN25 E2 arm); nothing for any other enum.
    fn nullable_some(&self, tp: u16, values: &[(u16, String)]) -> String {
        if !self.stores.types[tp as usize]
            .name
            .starts_with("__nullable<")
        {
            return String::new();
        }
        let Some((k, (vtp, _))) = values.iter().enumerate().find(|(_, (_, n))| n == "Some") else {
            return String::new();
        };
        let (Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
            &self.stores.types[*vtp as usize].parts
        else {
            return String::new();
        };
        fields
            .iter()
            .find(|f| f.name == "payload")
            .map_or_else(String::new, |f| {
                format!(
                    ", .some = {}, .payload_tp = {}, .payload_pos = {}",
                    k + 1,
                    f.content,
                    f.position
                )
            })
    }

    /// A collection's row: its kind, element, key parts and whether its records are linked.
    fn keyed_row(&self, tp: u16, c: u16) -> String {
        let (keys, nk) = self.keys_of(tp);
        let keyed = match self.stores.types[tp as usize].parts {
            Parts::Array(_) => "LOFT_P_ARRAY",
            Parts::Hash(..) => "LOFT_KEYED_HASH",
            Parts::Sorted(..) => "LOFT_KEYED_SORTED",
            Parts::Index(..) => "LOFT_KEYED_INDEX",
            Parts::Ordered(..) => "LOFT_KEYED_ORDERED",
            Parts::Radix(..) => "LOFT_KEYED_SPATIAL",
            _ => "LOFT_KEYED_TRIE",
        };
        format!(
            ".kind = LOFT_P_KEYED, .elem = {c}, .keyed = {keyed}, .keys = {keys}, .nk = {nk}, .linked = {}",
            u8::from(self.stores.is_linked(c))
        )
    }

    /// The parse table, `loft_ptypes`, indexed by type number; nothing when no parse is
    /// written.
    pub(crate) fn parse_table(&self) -> String {
        let types = self.parse_types.borrow();
        let Some(&last) = types.last() else {
            // A split build reads JSON in every unit (`unit_defines`): the walk's table is the
            // runtime's copy of the type table (`loft_T`, null in a program that names no
            // type), and no type has a parse row.
            return if self.split_units.get() {
                "static const loft_tdesc *loft_parse_types(loft_cx *cx) { (void) cx; return loft_T; }\n".to_string()
            } else {
                String::new()
            };
        };
        let mut out = String::new();
        let mut rows = Vec::new();
        for &tp in types.iter() {
            let t = &self.stores.types[tp as usize];
            let size = self.stores.size(tp);
            let narrow = |kind: &str, min: i32, null: bool| {
                format!(
                    ".kind = {kind}, .min = {min}, .nullable = {}",
                    u8::from(null)
                )
            };
            let row = match &t.parts {
                _ if tp <= 6 => format!(".kind = {tp}"),
                _ if t.is_function() => ".kind = LOFT_P_FN".to_string(),
                Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                    self.record_row(&mut out, tp, fields)
                }
                Parts::Vector(c) => format!(".kind = LOFT_P_VECTOR, .elem = {c}"),
                Parts::Hash(c, _)
                | Parts::Sorted(c, _)
                | Parts::Index(c, _)
                | Parts::Ordered(c, _)
                | Parts::Radix(c, _)
                | Parts::Trie(c, _)
                | Parts::Array(c) => self.keyed_row(tp, *c),
                Parts::Enum(values) => {
                    let variant_types: Vec<String> =
                        values.iter().map(|(v, _)| v.to_string()).collect();
                    let _ = writeln!(
                        out,
                        "static const uint16_t loft_pv{tp}[] = {{ {} }};",
                        if variant_types.is_empty() {
                            "0".to_string()
                        } else {
                            variant_types.join(", ")
                        }
                    );
                    let strict = !t.declared_name().starts_with("__") && t.name != "JsonValue";
                    format!(
                        ".kind = LOFT_P_ENUM, .n = {}, .vnames = {}, .vtypes = loft_pv{tp}, .strict_enum = {}, .dflt = {}{}",
                        values.len(),
                        self.enum_names(tp),
                        u8::from(strict),
                        t.default_tag,
                        self.nullable_some(tp, values)
                    )
                }
                Parts::Byte(min, null) => narrow("LOFT_P_BYTE", *min, *null),
                Parts::Short(min, null) => narrow("LOFT_P_SHORT", *min, *null),
                Parts::ShortRaw(min, null) => narrow("LOFT_P_SHORTRAW", *min, *null),
                Parts::Int(min, null) => narrow("LOFT_P_NINT", *min, *null),
                Parts::IntRaw(min, null) => narrow("LOFT_P_NINTRAW", *min, *null),
                Parts::DbRef => ".kind = LOFT_P_DBREF".to_string(),
                Parts::ChildRec(c) => format!(
                    ".kind = LOFT_P_CHILD, .elem = {}",
                    if self.stores.child_rec_is_value(*c) {
                        *c
                    } else {
                        u16::MAX
                    }
                ),
                Parts::Base => ".kind = LOFT_P_OTHER".to_string(),
            };
            let row = format!(
                "{{ {row}, .size = {size}, .name = {}{}{} }}",
                c_string(&t.name),
                self.refs_flag(tp),
                self.owes_flag(tp)
            );
            rows.push(format!("[{tp}] = {row}"));
        }
        // A split build's table is the link's, read by every unit (`Cx::parse_number`).
        let (storage, types_of) = if self.split_units.get() {
            ("", "")
        } else {
            (
                "static ",
                "static const loft_tdesc *loft_parse_types(loft_cx *cx) { (void) cx; return loft_types; }\n",
            )
        };
        let _ = writeln!(
            out,
            "{storage}const loft_ptype loft_ptypes[{}] = {{ {} }};",
            u32::from(last) + 1,
            rows.join(", ")
        );
        out.push_str(types_of);
        out
    }

    /// `loft_is_main_vector`: the types a vector variable's own store is minted as
    /// (`main_vector<T>`), which a whole-vector write delivers parse errors into.
    pub(crate) fn main_vector_test(&self) -> String {
        let cases: Vec<String> = self
            .stores
            .types
            .iter()
            .enumerate()
            .filter(|(_, t)| t.name.starts_with("main_vector<"))
            .map(|(tp, _)| format!("    case {tp}:"))
            .collect();
        if cases.is_empty() {
            return "static int loft_is_main_vector(loft_cx *cx, uint16_t tp) {\n    (void) tp;\n    return 0;\n}\n"
                .to_string();
        }
        format!(
            "static int loft_is_main_vector(loft_cx *cx, uint16_t tp) {{\n    switch (tp) {{\n{}\n        return 1;\n    default:\n        return 0;\n    }}\n}}\n",
            cases.join("\n")
        )
    }

    /// A field's row: its name, type, position, declared nullability, whether the absent
    /// pass passes it over (`enum`), whether it is the `type` tag a prefill stamps, and its
    /// declared default as the literal `write_declared_default` walks in.
    /// The group the `i`-th field of struct `tp` is a member of (`@FR-Col-Group`): its members
    /// — the field itself first — written as `loft_pg{tp}_{i}`, and the initializer tail a
    /// field row carries for it; the empty tail outside a group, or when a member is a kind
    /// a group does not carry (the record finish then files the field alone).
    fn parse_group(&self, out: &mut String, tp: u16, i: usize) -> String {
        let fld = u16::try_from(i).unwrap_or(u16::MAX);
        let siblings = self.group_siblings(tp, fld);
        if siblings.is_empty() {
            return String::new();
        }
        let mut members = vec![(
            self.stores.field_position(tp, fld),
            self.stores.field_type(tp, fld),
        )];
        members.extend(siblings);
        let Ok(rows) = members
            .iter()
            .map(|&(pos, mtp)| self.member_row(pos, mtp))
            .collect::<Result<Vec<_>, _>>()
        else {
            return String::new();
        };
        let Ok((elem, held, nullable)) = self.group_release(&members) else {
            return String::new();
        };
        let _ = writeln!(
            out,
            "static const loft_member loft_pg{tp}_{i}[] = {{ {} }};",
            rows.join(", ")
        );
        format!(
            ", loft_pg{tp}_{i}, {}, {elem}, {held}, {nullable}",
            members.len()
        )
    }

    /// The type a field of store type `content` holds a value of: itself, or the type of the
    /// record an out-of-line field names.
    fn held_type(&self, content: u16) -> usize {
        match self.stores.types[content as usize].parts {
            Parts::ChildRec(held) => held as usize,
            _ => content as usize,
        }
    }

    fn parse_field(&self, f: &crate::database::Field, group: &str) -> String {
        let (dkind, di, dbits, ds) = match &f.default {
            None => ("LOFT_PD_NONE", 0, 0, String::new()),
            // (A variant of an enum held out of line is written by name too.)
            Some(Content::Long(n)) => match &self.stores.types[self.held_type(f.content)].parts {
                Parts::Enum(vals) if *n > 0 && (*n as usize) <= vals.len() => {
                    ("LOFT_PD_STR", 0, 0, vals[*n as usize - 1].1.clone())
                }
                _ if f.content == 4 => ("LOFT_PD_BOOL", *n, 0, String::new()),
                _ => ("LOFT_PD_INT", *n, 0, String::new()),
            },
            Some(Content::Float(v)) => ("LOFT_PD_NUMBER", 0, v.to_bits(), String::new()),
            Some(Content::Single(v)) => {
                ("LOFT_PD_NUMBER", 0, f64::from(*v).to_bits(), String::new())
            }
            Some(Content::Str(s)) => ("LOFT_PD_STR", 0, 0, s.str().to_string()),
        };
        let computed = if f.computed {
            " | LOFT_PD_COMPUTED"
        } else {
            ""
        };
        // Every field written, positionally: a row that stopped early would leave the group and
        // the target to the compiler's zero, which `-Wextra` reports at every row.
        let group = if group.is_empty() {
            ", 0, 0, 0, 0, 0"
        } else {
            group
        };
        let target = self.reference_target(f).unwrap_or(0);
        let range = f.range.map_or("0, 0, 0, 0".to_string(), |r| {
            format!(
                "1, INT64_C({}), INT64_C({}), {}",
                r.low,
                r.high,
                c_int64(r.absent)
            )
        });
        format!(
            "{{ {}, {}, {}, {}, {}, {}, {dkind}{computed}, {}, UINT64_C({dbits:#x}), {}, {}{group}, {target}, {range}, {} }}",
            c_string(&f.name),
            f.content,
            f.position,
            u8::from(f.nullable),
            // No absent pass writes the `enum` tag, nor a view of a linked group: the records
            // its owner holds fill it (`write_absent_fields`).
            u8::from(f.name == "enum" || f.other_indexes().first() == Some(&u16::MAX)),
            u8::from(f.name == "type" && f.position == 0),
            c_int64(di),
            c_string(&ds),
            ds.len(),
            f.elem_null
        )
    }
}

/// `n` in a table's initialiser: `INT64_C` cannot spell the lowest number.
fn c_int64(n: i64) -> String {
    if n == i64::MIN {
        "INT64_MIN".to_string()
    } else {
        format!("INT64_C({n})")
    }
}
