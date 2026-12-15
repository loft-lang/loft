// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: a second compiled target, C
//! The binary form of a value in C — what `f += v` writes and `f#read(n) as T` reads into a
//! value, which the interpreter writes with `Stores::read_data` and reads with
//! `Stores::write_data` (`src/database/io.rs`).  The emitter writes one `loft_ser{tp}` /
//! `loft_de{tp}` pair per type a program writes or reads; the builtin types' pairs are in
//! `loft_io.h`.
use super::Cx;
use crate::database::{Field, Parts};
use std::fmt::Write as _;

impl Cx<'_> {
    /// Register type `tp` and every type its binary form reaches, or refuse a kind that has
    /// none (a keyed collection, a stored reference: store-internal, as the interpreter says).
    pub(crate) fn ser_type(&self, tp: u16) -> Result<(), String> {
        if tp <= 6 || self.ser_types.borrow().contains(&tp) {
            return Ok(());
        }
        let t = self
            .stores
            .types
            .get(tp as usize)
            .ok_or("a binary form of an unknown type")?;
        self.ser_types.borrow_mut().insert(tp);
        let r = match &t.parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => fields
                .iter()
                .filter(|f| Self::serialised(f))
                .try_for_each(|f| self.ser_type(f.content)),
            Parts::Vector(elem) => self.ser_type(*elem),
            Parts::Enum(_)
            | Parts::Byte(..)
            | Parts::Short(..)
            | Parts::ShortRaw(..)
            | Parts::Int(..)
            | Parts::IntRaw(..) => Ok(()),
            other => {
                let kind = format!("{other:?}");
                Err(format!(
                    "a binary form of a {}",
                    kind.split(['(', ' '])
                        .next()
                        .unwrap_or("value")
                        .to_lowercase()
                ))
            }
        };
        if r.is_err() {
            self.ser_types.borrow_mut().remove(&tp);
        }
        r
    }

    /// A field that is part of a record's binary form: not a variant's tag, and placed.
    fn serialised(f: &Field) -> bool {
        f.name != "enum" && f.position != u16::MAX
    }

    /// Every registered type's writer and reader.
    pub(crate) fn ser_code(&self) -> String {
        let types = self.table_order(&self.ser_types.borrow());
        let mut out = String::new();
        for &tp in types.iter() {
            let sx = self.table_suffix(tp);
            let _ = writeln!(
                out,
                "static void loft_ser{sx}(loft_cx *cx, loft_text *b, loft_ref r, int le);\nstatic void loft_de{sx}(loft_cx *cx, loft_ref r, int le, const uint8_t *d, size_t n);"
            );
        }
        for &tp in types.iter() {
            let sx = self.table_suffix(tp);
            let _ = writeln!(
                out,
                "static void loft_ser{sx}(loft_cx *cx, loft_text *b, loft_ref r, int le) {{"
            );
            self.ser_body(&mut out, tp);
            out.push_str("}\n");
            let _ = writeln!(
                out,
                "static void loft_de{sx}(loft_cx *cx, loft_ref r, int le, const uint8_t *d, size_t n) {{"
            );
            self.de_body(&mut out, tp);
            out.push_str("}\n");
        }
        out
    }

    /// `read_data`: the value at `r` appended to `b`.
    fn ser_body(&self, out: &mut String, tp: u16) {
        out.push_str("    loft_store_t *s = loft_store_of(cx, r);\n    (void) s; (void) le;\n");
        match &self.stores.types[tp as usize].parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                for f in fields.iter().filter(|f| Self::serialised(f)) {
                    let _ = writeln!(
                        out,
                        "    loft_ser{}(cx, b, loft_field(cx, r, {}), le);",
                        self.table_suffix(f.content),
                        f.position
                    );
                }
            }
            // @FR-L-Narrow-Decode — a narrow integer's file form is its value, the bias undone.
            Parts::Short(min, _) => {
                let _ = writeln!(
                    out,
                    "    uint16_t raw;\n    memcpy(&raw, loft_at(cx, s, r.rec, r.pos), 2);\n    loft_put(cx, b, raw ? (uint16_t) (uint32_t) ((int64_t) raw - 1 + ({min})) : 0, 2, le);"
                );
            }
            Parts::ShortRaw(from, _) => {
                let _ = writeln!(
                    out,
                    "    uint16_t raw;\n    memcpy(&raw, loft_at(cx, s, r.rec, r.pos), 2);\n    loft_put(cx, b, (uint16_t) (uint32_t) ((int64_t) raw + ({from})), 2, le);"
                );
            }
            Parts::Int(..) | Parts::IntRaw(..) => {
                out.push_str("    loft_put(cx, b, loft_u32(cx, s, r.rec, r.pos), 4, le);\n");
            }
            Parts::Vector(elem) => {
                let esx = self.table_suffix(*elem);
                let size = self.stores.size(*elem);
                let _ = writeln!(
                    out,
                    "    uint32_t v = loft_collection_rec(cx, s, r.rec, r.pos);\n    uint32_t n = v == 0 ? 0 : loft_u32(cx, s, v, 4);"
                );
                // A vector of elements whose stored bytes ARE their written bytes, in the
                // host's order (a byte has no order), is one block: the elements lie side by
                // side from byte 8 of the vector's record.  glb `save_glb`: -44 %.
                if let Some(w) = self.raw_width(*elem)
                    && w == size as usize
                {
                    let order = if w == 1 {
                        "1".to_string()
                    } else {
                        "le == loft_host_le(cx)".to_string()
                    };
                    let _ = writeln!(
                        out,
                        "    if (n && {order}) {{ loft_push(cx, b, (const char *) loft_at(cx, s, v, 8), (size_t) n * {w}); return; }}"
                    );
                }
                let _ = writeln!(
                    out,
                    "    for (uint32_t i = 0; i < n; i++) {{\n        loft_ref e = {{ r.store_nr, v, 8 + i * {size}, 0 }};\n        loft_ser{esx}(cx, b, e, le);\n    }}"
                );
            }
            Parts::Byte(min, _) if *min != 0 => {
                let _ = writeln!(
                    out,
                    "    loft_push_char(cx, b, (char) (uint8_t) (uint32_t) ((int64_t) *loft_at(cx, s, r.rec, r.pos) + ({min})));"
                );
            }
            // A plain enum and a byte from zero: the stored byte.
            _ => out.push_str("    loft_push_char(cx, b, (char) *loft_at(cx, s, r.rec, r.pos));\n"),
        }
    }

    /// The width of a value of type `tp` whose written bytes are its stored bytes in the host's
    /// order (`loft_put` of the stored word, or the stored byte): the builtin integers, floats,
    /// singles, characters and booleans, the 4-byte integers, and the plain bytes and enums.
    /// `None` for a biased or offset narrow integer, a text, a record and a collection.
    fn raw_width(&self, tp: u16) -> Option<usize> {
        match &self.stores.types[tp as usize].parts {
            Parts::Base => match tp {
                0 | 1 | 3 => Some(8),
                2 | 6 => Some(4),
                4 => Some(1),
                _ => None,
            },
            Parts::Int(..) | Parts::IntRaw(..) => Some(4),
            Parts::Byte(0, _) | Parts::Enum(..) => Some(1),
            _ => None,
        }
    }

    /// `write_data`: the value at `r` from the `n` bytes at `d`.
    fn de_body(&self, out: &mut String, tp: u16) {
        out.push_str(
            "    loft_store_t *s = loft_store_of(cx, r);\n    (void) s; (void) le; (void) n;\n",
        );
        match &self.stores.types[tp as usize].parts {
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                let mut off = 0usize;
                for f in fields.iter().filter(|f| Self::serialised(f)) {
                    let _ = writeln!(
                        out,
                        "    loft_de{}(cx, loft_field(cx, r, {}), le, d + {off}, n > {off} ? n - {off} : 0);",
                        self.table_suffix(f.content),
                        f.position
                    );
                    off += self.stores.binary_size(f.content);
                }
            }
            // @FR-L-Narrow-Decode — the file bytes are the value modulo the width: the one
            // value in `[min, min + 65536)` they name is stored.
            Parts::Short(min, _) => {
                let _ = writeln!(
                    out,
                    "    uint16_t u = (uint16_t) loft_take(cx, d, 2, le);\n    loft_set_short(cx, r, 0, {min}, (int64_t) ({min}) + (int64_t) (uint16_t) (u - (uint16_t) (int64_t) ({min})));"
                );
            }
            Parts::ShortRaw(from, _) => {
                let _ = writeln!(
                    out,
                    "    uint16_t u = (uint16_t) loft_take(cx, d, 2, le);\n    loft_set_short_raw(cx, r, 0, {from}, (int64_t) ({from}) + (int64_t) (uint16_t) (u - (uint16_t) (int64_t) ({from})));"
                );
            }
            Parts::Int(..) | Parts::IntRaw(..) => out.push_str(
                "    uint32_t u = (uint32_t) loft_take(cx, d, 4, le);\n    memcpy(loft_at(cx, s, r.rec, r.pos), &u, 4);\n",
            ),
            Parts::Vector(elem) => {
                let esx = self.table_suffix(*elem);
                let size = self.stores.size(*elem);
                let wire = match self.stores.binary_size(*elem) {
                    0 => usize::from(size),
                    w => w,
                };
                if size != 0 {
                    let _ = writeln!(
                        out,
                        "    for (size_t i = 0; i < n / {wire}; i++) {{\n        loft_ref e = loft_vec_append(cx, r, {size});\n        loft_de{esx}(cx, e, le, d + i * {wire}, {wire});\n        loft_vec_finish(cx, r);\n    }}"
                    );
                }
            }
            // The stored code of the value the byte names: `value - min`, modulo 256.
            Parts::Byte(min, _) if *min != 0 => {
                let _ = writeln!(
                    out,
                    "    *loft_at(cx, s, r.rec, r.pos) = (uint8_t) (uint32_t) ((int64_t) d[0] - ({min}));"
                );
            }
            // A byte that names no variant reads as null (`Stores::write_data`).
            Parts::Enum(values) => {
                let _ = writeln!(
                    out,
                    "    *loft_at(cx, s, r.rec, r.pos) = d[0] <= {} ? d[0] : 0;",
                    values.len()
                );
            }
            _ => out.push_str("    *loft_at(cx, s, r.rec, r.pos) = d[0];\n"),
        }
    }
}
