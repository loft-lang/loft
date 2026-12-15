// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I68 — Native Rust generator: a second compiled target, C

//! Files as C: a `File`'s description, its text, a value written to it or read from it in its
//! binary form, its position, size and length, and the filesystem's own operations.  The
//! runtime half is `loft_io.h`; the binary forms of the program's types are `crate::c::files`.

use super::{CType, E, FnWriter, K, as_int, as_ref, as_view};
use crate::data::Value;
use crate::database::Parts;

impl FnWriter<'_> {
    /// The variable an `OpCreateStack(v)` operand names: where the bytecode hands a file operation
    /// the slot of the value it writes or reads, the C hands it the variable.
    fn stack_var(&self, v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Call(d, args) if self.cx.data.def(*d).name() == "OpCreateStack" => {
                match args.as_slice() {
                    [Value::Var(var)] => Some(*var),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// `deliver(tag, value)` (`OpDeliver`, `Stores::deliver_loopback`): the value's bytes through
    /// its layout, by the walker the unit writes for its type (`deliver.rs`).
    fn deliver(&mut self, tag: &Value, val: &Value, tp: &Value, ind: usize) -> Result<E, String> {
        let tp = u16::try_from(Self::literal(tp, "type")?)
            .map_err(|_| "a type number out of range".to_string())?;
        let name = self
            .cx
            .stores
            .types
            .get(tp as usize)
            .map_or_else(|| format!("#{tp}"), |t| t.name.clone());
        let f = self.cx.deliver_type(tp);
        let (desc, flat) = self.cx.deliver_page(tp);
        let (tag, val) = self.two("OpDeliver", &[tag, val], ind)?;
        Ok(E::new(
            format!(
                "loft_deliver(cx, {}, {}, {f}, {}, {tp_c}, {desc}, {flat})",
                as_int(tag)?,
                super::c_string(&name),
                as_ref(val)?,
                tp_c = self.cx.type_number(tp)
            ),
            K::Void,
        ))
    }

    /// `expose(tag, value)` / `release(tag, value)` (`Stores::expose_value` / `release_value`):
    /// the value's store locked read-only while the host holds it, and unlocked; on a page the
    /// host is handed the value as `deliver` hands it, and told when it is released.
    fn expose(&mut self, name: &str, args: [&Value; 3], ind: usize) -> Result<E, String> {
        let [tag, val, tp] = args;
        let (tag, val) = self.two(name, &[tag, val], ind)?;
        let (tag, val) = (as_int(tag)?, as_ref(val)?);
        if name == "OpRelease" {
            return Ok(E::new(format!("loft_release(cx, {tag}, {val})"), K::Void));
        }
        let tp = u16::try_from(Self::literal(tp, "type")?)
            .map_err(|_| "a type number out of range".to_string())?;
        let (desc, flat) = self.cx.deliver_page(tp);
        Ok(E::new(
            format!(
                "loft_expose(cx, {tag}, {val}, {tp_c}, {desc}, {flat})",
                tp_c = self.cx.type_number(tp)
            ),
            K::Void,
        ))
    }

    /// The file operators, or `None` for another.
    pub(super) fn file_operator(
        &mut self,
        name: &str,
        args: &[Value],
        ind: usize,
    ) -> Result<Option<E>, String> {
        let one = |s: &mut Self, f: &str, k: K| -> Result<Option<E>, String> {
            let a = s.expr(&args[0], ind)?;
            Ok(Some(E::new(format!("{f}(cx, {})", as_ref(a)?), k)))
        };
        let path = |s: &mut Self, f: &str| -> Result<Option<E>, String> {
            let a = s.expr(&args[0], ind)?;
            Ok(Some(E::new(format!("{f}(cx, {})", as_view(a)?), K::Int)))
        };
        match (name, args) {
            ("OpDeliver", [tag, val, tp]) => self.deliver(tag, val, tp, ind).map(Some),
            ("OpExpose" | "OpRelease", [tag, val, tp]) => {
                self.expose(name, [tag, val, tp], ind).map(Some)
            }
            ("OpGetFile", [_]) => one(self, "loft_get_file", K::Bool),
            ("OpSizeFile", [_]) => one(self, "loft_size_file", K::Int),
            ("OpSyncFile", [_]) => one(self, "loft_sync_file", K::Bool),
            ("OpDelete", [_]) => path(self, "loft_fs_delete"),
            ("OpRmdir", [_]) => path(self, "loft_fs_rmdir"),
            ("OpMkdir", [p]) => {
                let p = self.expr(p, ind)?;
                Ok(Some(E::new(
                    format!("loft_fs_mkdir(cx, {}, 0)", as_view(p)?),
                    K::Int,
                )))
            }
            ("OpMkdirAll", [p]) => {
                let p = self.expr(p, ind)?;
                Ok(Some(E::new(
                    format!("loft_fs_mkdir(cx, {}, 1)", as_view(p)?),
                    K::Int,
                )))
            }
            ("OpMoveFile", [_, _]) => {
                let (a, b) = self.two(name, args, ind)?;
                Ok(Some(E::new(
                    format!("loft_fs_move(cx, {}, {})", as_view(a)?, as_view(b)?),
                    K::Int,
                )))
            }
            ("OpSeekFile" | "OpTruncateFile", [_, _]) => {
                let (f, n) = self.two(name, args, ind)?;
                let (call, k) = if name == "OpSeekFile" {
                    ("loft_seek_file", K::Void)
                } else {
                    ("loft_truncate_file", K::Bool)
                };
                Ok(Some(E::new(
                    format!("{call}(cx, {}, {})", as_ref(f)?, as_int(n)?),
                    k,
                )))
            }
            ("OpGetFileText", [f, t]) => {
                let dest = match self.stack_var(t) {
                    Some(v) => self.text_dest(&Value::Var(v))?,
                    None => self.text_dest(t)?,
                };
                let f = self.expr(f, ind)?;
                Ok(Some(E::new(
                    format!("loft_get_file_text(cx, {}, &{dest})", as_ref(f)?),
                    K::Void,
                )))
            }
            ("OpGetDir", [_, _]) => {
                let file = self.cx.stores.name("File");
                let size = self.cx.stores.size(file);
                let (p, v) = self.two(name, args, ind)?;
                Ok(Some(E::new(
                    format!("loft_get_dir(cx, {}, {}, {size})", as_view(p)?, as_ref(v)?),
                    K::Bool,
                )))
            }
            ("OpWriteFile", [f, v, tp]) => self.write_file(f, v, tp, ind).map(Some),
            ("OpReadFile", [f, v, n, tp]) => self.read_file(f, v, n, tp, ind).map(Some),
            _ => Ok(None),
        }
    }

    /// The narrow storage kind of type `tp` — `Parts::Byte` and the other sized integers — and
    /// whether it is signed (its range starts below 0), or `None` for any other type.
    fn narrow_kind(&self, tp: u16) -> Option<(u8, bool)> {
        match self.cx.stores.types.get(tp as usize).map(|t| &t.parts)? {
            Parts::Byte(from, _) => Some((1, *from < 0)),
            Parts::Short(from, _) | Parts::ShortRaw(from, _) => Some((2, *from < 0)),
            Parts::Int(..) => Some((4, true)),
            Parts::IntRaw(..) => Some((4, false)),
            _ => None,
        }
    }

    /// `@FR-R-FileHold`'s typed read:
    /// `(width, signed)` when `OpReadFile(f, OpCreateStack(v), n, tp)` lands a fixed-width
    /// integer whole in an integer local — `n` a literal equal to the width, `integer` and
    /// `long` eight bytes signed, a byte or short type signed by its range, a four-byte type
    /// signed; anything else reads through the record.
    pub(super) fn held_read_shape(&self, args: &[Value]) -> Option<(u8, bool)> {
        let [_, v, n, tp] = args else { return None };
        let var = self.stack_var(v)?;
        if self.shapes.get(var as usize) != Some(&CType::Int) {
            return None;
        }
        let n = match n.unspan() {
            Value::Int(n) => i64::from(*n),
            Value::Long(n) => *n,
            _ => return None,
        };
        let Value::Int(tp) = tp.unspan() else {
            return None;
        };
        let (width, signed) = match *tp {
            0 | 1 => (8, true),
            4 | 6 => return None,
            t => match &self.cx.stores.types.get(usize::try_from(t).ok()?)?.parts {
                Parts::Byte(from, _) => (1, *from < 0),
                Parts::Short(from, _) | Parts::ShortRaw(from, _) => (2, *from < 0),
                Parts::Int(_, _) => (4, true),
                _ => return None,
            },
        };
        (n == i64::from(width)).then_some((width, signed))
    }

    /// `@FR-R-TypedRead`'s float clause: `OpReadFile(f, OpCreateStack(v), 8, float)` lands a
    /// `float` whole in a float local — eight bytes, decoded as the record's read decodes them.
    pub(super) fn held_float_shape(&self, args: &[Value]) -> bool {
        let [_, v, n, tp] = args else { return false };
        let Some(var) = self.stack_var(v) else {
            return false;
        };
        self.shapes.get(var as usize) == Some(&CType::Float)
            && matches!(n.unspan(), Value::Int(8))
            && matches!(tp.unspan(), Value::Int(3))
    }

    /// `@FR-R-FileHold` — before loop `b`: when it reads one `File` that nothing else in it can
    /// see (`lower::file_hold::held_file`) and no enclosing loop holds it, a `loft_fcur` takes
    /// the record's cursor here and gives it back on every exit (`release_holds`): the loop's
    /// end, a `break` or `continue` past it, a `return`.  `LOFT_NO_FILE_HOLD=1` holds nothing,
    /// as on native.
    pub(super) fn open_file_hold(
        &mut self,
        b: &crate::data::Block,
        ind: usize,
    ) -> Result<bool, String> {
        if !crate::keys::file_hold_enabled() || self.gen_elem.is_some() {
            return Ok(false);
        }
        let typed =
            |args: &[Value]| self.held_read_shape(args).is_some() || self.held_float_shape(args);
        let Some(f) = crate::lower::file_hold::held_file(b, self.cx.data, self.d, &typed) else {
            return Ok(false);
        };
        if self.file_holds.iter().any(|(held, _, _)| *held == f) {
            return Ok(false);
        }
        let c = format!("fc{}", self.decls.len() + 1);
        // The buffer stays put; its position `{c}p` is a local only inlined reads reach (`loft_fpos`).
        self.decls.push(format!("loft_fcur {c};"));
        self.decls.push(format!("loft_fpos {c}p;"));
        let file = self.expr(&Value::Var(f), ind)?;
        self.line(
            ind,
            &format!("{c}p = loft_fcur_hold(cx, &{c}, {});", as_ref(file)?),
        );
        crate::rewrite_census::fired("R-FileHold", 1);
        // The loop takes the next index in `loops` once `loop_stmt` pushes it.
        self.file_holds.push((f, c, self.loops.len()));
        Ok(true)
    }

    /// How many variants plain enum `tp` has: its bytes 1 to that name one.
    fn enum_count(&self, tp: u16) -> usize {
        match self.cx.stores.types.get(tp as usize).map(|t| &t.parts) {
            Some(Parts::Enum(values)) => values.len(),
            _ => 0,
        }
    }

    /// Is type `tp` a plain enum, written and read as its one byte?
    fn plain_enum(&self, tp: u16) -> bool {
        matches!(
            self.cx.stores.types.get(tp as usize).map(|t| &t.parts),
            Some(Parts::Enum(_))
        )
    }

    /// `OpWriteFile(f, OpCreateStack(v), tp)` (State::write_file): `v` in its binary form at the
    /// File's next position.
    fn write_file(&mut self, f: &Value, v: &Value, tp: &Value, ind: usize) -> Result<E, String> {
        let var = self
            .stack_var(v)
            .ok_or("a file write of a value that is not a variable")?;
        let tp = u16::try_from(Self::literal(tp, "type")?)
            .map_err(|_| "a type number out of range".to_string())?;
        let file = self.expr(f, ind)?;
        let fr = self.temp(CType::Ref);
        self.line(ind, &format!("{fr} = {};", as_ref(file)?));
        let value = self.expr(&Value::Var(var), ind)?;
        let put =
            |n: u8, x: &str| format!("loft_put(cx, &loft_b, (uint64_t) ({x}), {n}, loft_le);");
        let ser = match (tp, self.narrow_kind(tp)) {
            (0 | 1, _) => put(8, &as_int(value)?),
            (2, _) => put(4, &format!("loft_bits32(cx, {})", super::as_single(value)?)),
            (3, _) => put(8, &format!("loft_bits64(cx, {})", super::as_float(value)?)),
            (4, _) => format!(
                "loft_push_char(cx, &loft_b, (char) {});",
                super::as_bool(value)?
            ),
            (5, _) => format!("loft_text_append(cx, &loft_b, {});", as_view(value)?),
            (6, _) => put(4, &super::as_char(value)?),
            (_, Some((n, _))) => put(n, &format!("(uint64_t) {}", as_int(value)?)),
            _ if self.plain_enum(tp) => format!(
                "loft_push_char(cx, &loft_b, (char) {});",
                super::as_enum(value)?
            ),
            _ => {
                self.cx.ser_type(tp)?;
                format!(
                    "loft_ser{}(cx, &loft_b, {}, loft_le);",
                    self.cx.table_suffix(tp),
                    as_ref(value)?
                )
            }
        };
        self.line(ind, "{");
        self.line(ind + 1, "loft_text loft_b = { 0, 0, 0 };");
        // The byte order only where the encoding reads it (a text appends as it stands).
        if ser.contains("loft_le") {
            self.line(ind + 1, &format!("int loft_le = loft_file_le(cx, {fr});"));
        }
        self.line(ind + 1, &ser);
        self.line(ind + 1, &format!("loft_write_file(cx, {fr}, &loft_b);"));
        self.line(ind + 1, "loft_text_free(cx, &loft_b);");
        self.line(ind, "}");
        Ok(E::new("(void) 0", K::Void))
    }

    /// `OpReadFile(f, OpCreateStack(v), n, tp)` (State::read_file and `dispatch_read_data`): `n`
    /// bytes from the File's next position, decoded into `v` — a text takes what arrived; any
    /// other value only all `n` bytes, and no fewer than its width, or it stays as it was.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per value kind the read decodes"
    )]
    fn read_file(
        &mut self,
        f: &Value,
        v: &Value,
        n: &Value,
        tp: &Value,
        ind: usize,
    ) -> Result<E, String> {
        let var = self
            .stack_var(v)
            .ok_or("a file read into a value that is not a variable")?;
        let tp = u16::try_from(Self::literal(tp, "type")?)
            .map_err(|_| "a type number out of range".to_string())?;
        if let Value::Var(fv) = f.unspan()
            && let Some((_, c, _)) = self
                .file_holds
                .iter()
                .find(|(held, _, _)| held == fv)
                .cloned()
            && let Some((w, signed)) =
                self.held_read_shape(&[f.clone(), v.clone(), n.clone(), Value::Int(i32::from(tp))])
        {
            // `@FR-R-TypedRead`: the width and sign fixed at the site, as native counts them.
            crate::rewrite_census::fired("R-TypedRead", 1);
            let name = self.var(var);
            self.line(
                ind,
                &format!(
                    "loft_fcur_read(cx, &{c}, &{c}p, {w}, {}, &{name});",
                    i32::from(signed)
                ),
            );
            return Ok(E::new("(void) 0", K::Void));
        }
        if let Value::Var(fv) = f.unspan()
            && let Some((_, c, _)) = self
                .file_holds
                .iter()
                .find(|(held, _, _)| held == fv)
                .cloned()
            && self.held_float_shape(&[f.clone(), v.clone(), n.clone(), Value::Int(i32::from(tp))])
        {
            crate::rewrite_census::fired("R-TypedRead/float", 1);
            let name = self.var(var);
            self.line(ind, &format!("loft_fcur_readf(cx, &{c}, &{c}p, &{name});"));
            return Ok(E::new("(void) 0", K::Void));
        }
        let (file, count) = self.two("OpReadFile", &[f, n], ind)?;
        let (fr, nr) = (self.temp(CType::Ref), self.temp(CType::Int));
        self.line(ind, &format!("{fr} = {};", as_ref(file)?));
        self.line(ind, &format!("{nr} = {};", as_int(count)?));
        let text = self.cx.stores.is_text_type(tp);
        let width = self.cx.stores.binary_size(tp);
        let name = self.var(var);
        let take = |n: u8| format!("loft_take(cx, loft_d, {n}, loft_le)");
        // `@FR-R-TypedRead`: the C decodes every read at its site; the census counts the
        // rule's own domain, a fixed-width integer into an `integer` local, as native does.
        if matches!(tp, 0 | 1) || (!text && self.narrow_kind(tp).is_some()) {
            crate::rewrite_census::fired("R-TypedRead", 1);
        }
        let set = match (tp, self.narrow_kind(tp)) {
            _ if text => {
                if !(self.shapes[var as usize] == CType::Text && self.text_held(var)) {
                    return Err("a file read into a text that is not a local".into());
                }
                format!(
                    "loft_text_set(cx, &{name}, loft_lit(cx, (const char *) loft_d, (size_t) loft_n));"
                )
            }
            (0 | 1, _) => format!("{{ uint64_t u = {}; memcpy(&{name}, &u, 8); }}", take(8)),
            (2, _) => format!("{name} = loft_f32(cx, (uint32_t) {});", take(4)),
            (3, _) => format!("{name} = loft_f64(cx, {});", take(8)),
            (4, _) => format!("{name} = loft_d[0];"),
            // A character is a Unicode scalar value; any other word reads as null, as
            // `Stores::write_data` decodes it.
            (6, _) => format!("{name} = loft_char_of(cx, (int64_t) {});", take(4)),
            (_, Some((w, signed))) => {
                let bits = u32::from(w) * 8;
                if signed {
                    format!(
                        "{{ uint64_t u = {}; {name} = u >= (UINT64_C(1) << {}) ? (int64_t) u - (int64_t) (UINT64_C(1) << {bits}) : (int64_t) u; }}",
                        take(w),
                        bits - 1
                    )
                } else {
                    format!("{name} = (int64_t) {};", take(w))
                }
            }
            // A byte that names no variant reads as null (`Stores::write_data`).
            _ if self.plain_enum(tp) => format!(
                "{name} = loft_d[0] <= {} ? loft_d[0] : 0;",
                self.enum_count(tp)
            ),
            _ => {
                self.cx.ser_type(tp)?;
                format!(
                    "loft_de{}(cx, {name}, loft_le, loft_d, (size_t) loft_n);",
                    self.cx.table_suffix(tp)
                )
            }
        };
        self.line(ind, "{");
        // A read of up to 15 bytes lands in a stack buffer: no allocation per value.
        self.line(ind + 1, "uint8_t loft_b[16];");
        self.line(ind + 1, "uint8_t *loft_d;");
        self.line(
            ind + 1,
            &format!(
                "int64_t loft_n = loft_read_file_in(cx, {fr}, {nr}, {}, {width}, loft_b, sizeof loft_b, &loft_d);",
                i32::from(text)
            ),
        );
        self.line(ind + 1, &format!("int loft_le = loft_file_le(cx, {fr});"));
        let ok = if text {
            // A text is UTF-8: bytes that are not leave it as the read declared it (empty), as
            // `State::dispatch_read_data` does and as `text_from_bytes` answers for them.
            "loft_n >= 0 && loft_utf8_valid(cx, loft_d, (size_t) loft_n)".to_string()
        } else {
            format!("loft_n >= {width} && loft_n == {nr}")
        };
        self.line(ind + 1, &format!("if ({ok}) {set}"));
        self.line(ind + 1, "(void) loft_le;");
        self.line(ind + 1, "if (loft_d != loft_b) free(loft_d);");
        self.line(ind, "}");
        Ok(E::new("(void) 0", K::Void))
    }
}
