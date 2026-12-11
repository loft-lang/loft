// Copyright (c) 2024-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database subsystem (alloc / persistence / journal / snapshot / schema)
//! File I/O: reading and writing database content to/from files.

use crate::database::{Parts, Stores};
use crate::keys::DbRef;
use crate::store::Store;
use crate::vector;
#[cfg(not(host_fs))]
use std::io::{Seek as _, SeekFrom, Write as _};

enum Format {
    TextFile = 1,
    _LittleEndian = 2,
    _BigEndian = 3,
    Directory = 4,
    NotExists = 5,
}

/// The state of a `File` handle for a path that is not there: no position, no
/// size, `NotExists`.
///
/// Size stays 0 rather than the null every other "absent" answer uses, because
/// `File.size` is declared `not null` — `format == NotExists` is where a handle
/// says there is no file.  Every absent-file path funnels through here so no
/// caller leaves `File` fields uninitialised (loft#708).
fn fill_absent(store: &mut Store, file: &DbRef) {
    store.set_long(file.rec, file.pos, 0); // size
    store.set_long(file.rec, file.pos + 8, i64::MIN); // current
    store.set_long(file.rec, file.pos + 16, i64::MIN); // next
    store.set_byte(file.rec, file.pos + 32, 0, Format::NotExists as i32);
}

#[cfg(not(host_fs))]
fn fill_file(path: &crate::file_access::PathText, store: &mut Store, file: &DbRef) -> bool {
    store.set_long(file.rec, file.pos + 8, i64::MIN); // current
    store.set_long(file.rec, file.pos + 16, i64::MIN); // next
    if let Ok(data) = crate::file_access::metadata(path) {
        store.set_long(file.rec, file.pos, i64::MIN); // no size
        let tp = if data.is_dir() {
            Format::Directory
        } else if data.is_file() {
            store.set_long(file.rec, file.pos, data.len() as i64); // write size
            Format::TextFile
        } else {
            Format::NotExists
        };
        store.set_byte(file.rec, file.pos + 32, 0, tp as i32);
        true
    } else {
        fill_absent(store, file);
        false
    }
}

/// The value a narrow integer's file bytes name: the one in `[min, min + 2^bits)` congruent to
/// `raw`, the bytes read unsigned (`@FR-L-Narrow-Decode`).  `min` 0 answers `raw`; `i16`'s
/// -32768 answers the bytes read signed.
fn wire_value(raw: i32, min: i32, bits: u32) -> i32 {
    let span = 1i64 << bits;
    (i64::from(min) + (i64::from(raw) - i64::from(min)).rem_euclid(span)) as i32
}

/// Two file bytes read unsigned, in the file's order.
fn short_from(data: &[u8], little_endian: bool) -> u16 {
    let d: [u8; 2] = data[0..2].try_into().unwrap();
    if little_endian {
        u16::from_le_bytes(d)
    } else {
        u16::from_be_bytes(d)
    }
}

impl Stores {
    /// The width of a value of type `tp` when [`Self::read_data`] writes exactly the bytes
    /// the store holds for it, in the host's byte order — a plain 8-byte `integer`, `long`
    /// or `float`, a 4-byte `single` or `character`, and a 4-byte sized integer read raw.
    /// `None` for every type whose file form differs from its stored form: a byte or short
    /// stored with an offset, a boolean, text, a record, a collection.
    fn raw_file_width(&self, tp: u16) -> Option<u32> {
        match tp {
            0 | 1 | 3 => Some(8),
            2 | 6 => Some(4),
            4 | 5 => None,
            _ => match &self.types[tp as usize].parts {
                Parts::Int(_, _) | Parts::IntRaw(_, _) => Some(4),
                _ => None,
            },
        }
    }

    /// Append the `length` elements of the vector record `v_rec` (store `store_nr`) to
    /// `data` in file form — the one walk every vector write takes, a whole vector written
    /// by either backend and a vector field inside a record alike.  Elements whose stored
    /// bytes ARE their file bytes ([`Self::raw_file_width`], in the host's byte order) go out
    /// as one copy of the payload; every other element through [`Self::read_data`].
    pub fn write_vector_payload(
        &self,
        store_nr: u16,
        v_rec: u32,
        length: u32,
        elem_tp: u16,
        little_endian: bool,
        data: &mut Vec<u8>,
    ) {
        if v_rec == 0 || length == 0 {
            return;
        }
        let elem_size = u32::from(self.size(elem_tp));
        if little_endian == cfg!(target_endian = "little")
            && crate::keys::slice_write_enabled()
            && self.raw_file_width(elem_tp) == Some(elem_size)
        {
            let bytes = self.allocations[store_nr as usize].bytes_of(v_rec);
            let want = (length as usize) * (elem_size as usize);
            if bytes.len() >= want {
                data.extend_from_slice(&bytes[..want]);
                return;
            }
        }
        for i in 0..length {
            let elem = DbRef {
                store_nr,
                rec: v_rec,
                pos: 8 + elem_size * i,
            };
            self.read_data(&elem, elem_tp, little_endian, data);
        }
    }

    /// # Panics
    /// If `tp` refers to a type that is not implemented for file reading.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn read_data(&self, r: &DbRef, tp: u16, little_endian: bool, data: &mut Vec<u8>) {
        let store = &self.allocations[r.store_nr as usize];
        match tp {
            0 => {
                // integer (i64 post-2c)
                let v = store.get_int(r.rec, r.pos);
                (if little_endian {
                    v.to_le_bytes()
                } else {
                    v.to_be_bytes()
                })
                .iter()
                .for_each(|&x| data.push(x));
            }
            6 => {
                // character (u32)
                let v = store.get_u32_raw(r.rec, r.pos);
                (if little_endian {
                    v.to_le_bytes()
                } else {
                    v.to_be_bytes()
                })
                .iter()
                .for_each(|&x| data.push(x));
            }
            1 => {
                // long
                let v = store.get_long(r.rec, r.pos);
                (if little_endian {
                    v.to_le_bytes()
                } else {
                    v.to_be_bytes()
                })
                .iter()
                .for_each(|&x| data.push(x));
            }
            2 => {
                // single
                let v = store.get_single(r.rec, r.pos);
                (if little_endian {
                    v.to_le_bytes()
                } else {
                    v.to_be_bytes()
                })
                .iter()
                .for_each(|&x| data.push(x));
            }
            3 => {
                // float
                let v = store.get_float(r.rec, r.pos);
                (if little_endian {
                    v.to_le_bytes()
                } else {
                    v.to_be_bytes()
                })
                .iter()
                .for_each(|&x| data.push(x));
            }
            4 => {
                // boolean
                let v = store.get_byte(r.rec, r.pos, 0) as u8;
                data.push(v);
            }
            5 => {
                // text
                let v = store.get_str(store.get_u32_raw(r.rec, r.pos));
                v.as_bytes().iter().for_each(|&x| data.push(x));
            }
            _ => match self.types[tp as usize].parts.clone() {
                Parts::Struct(s) | Parts::EnumValue(_, s) => {
                    for f in &s {
                        if f.name == "enum" || f.position == u16::MAX {
                            continue;
                        }
                        let field_r = DbRef {
                            store_nr: r.store_nr,
                            rec: r.rec,
                            pos: r.pos + u32::from(f.position),
                        };
                        self.read_data(&field_r, f.content, little_endian, data);
                    }
                }
                Parts::Enum(_) => {
                    data.push(store.get_byte(r.rec, r.pos, 0) as u8);
                }
                // @FR-L-Narrow-Decode — a narrow integer's file form is its VALUE, the bias
                // undone, in the width's two's-complement bytes: an `i8` holding -5 writes 251,
                // as `f += x as i8` does, never the stored code 123.
                Parts::Byte(min, _) => {
                    data.push(store.get_byte(r.rec, r.pos, min) as u8);
                }
                Parts::Short(min, _) => {
                    let v = match store.get_short(r.rec, r.pos, min) {
                        i32::MIN => 0,
                        v => v as u16,
                    };
                    (if little_endian {
                        v.to_le_bytes()
                    } else {
                        v.to_be_bytes()
                    })
                    .iter()
                    .for_each(|&x| data.push(x));
                }
                Parts::ShortRaw(from, _) => {
                    let v = store.get_i16_raw(r.rec, r.pos, from) as i16;
                    (if little_endian {
                        v.to_le_bytes()
                    } else {
                        v.to_be_bytes()
                    })
                    .iter()
                    .for_each(|&x| data.push(x));
                }
                Parts::IntRaw(_, _) => {
                    let v = store.get_u32_raw(r.rec, r.pos);
                    (if little_endian {
                        v.to_le_bytes()
                    } else {
                        v.to_be_bytes()
                    })
                    .iter()
                    .for_each(|&x| data.push(x));
                }
                Parts::Int(_, _) => {
                    let v = store.get_i32_raw(r.rec, r.pos);
                    (if little_endian {
                        v.to_le_bytes()
                    } else {
                        v.to_be_bytes()
                    })
                    .iter()
                    .for_each(|&x| data.push(x));
                }
                Parts::Vector(elem_tp) => {
                    let v_rec = {
                        let store = &self.allocations[r.store_nr as usize];
                        store.get_u32_raw(r.rec, r.pos)
                    };
                    let length = if v_rec == 0 {
                        0u32
                    } else {
                        let store = &self.allocations[r.store_nr as usize];
                        store.get_u32_raw(v_rec, 4)
                    };
                    self.write_vector_payload(
                        r.store_nr,
                        v_rec,
                        length,
                        elem_tp,
                        little_endian,
                        data,
                    );
                }
                Parts::Array(elem_tp) => {
                    let store_nr = r.store_nr;
                    let store = &self.allocations[store_nr as usize];
                    let v_rec = store.get_u32_raw(r.rec, r.pos);
                    let length = if v_rec == 0 {
                        0u32
                    } else {
                        store.get_u32_raw(v_rec, 4)
                    };
                    // Collect elm_recs before the mutable borrow in read_data.
                    let elm_recs: Vec<u32> = (0..length)
                        .map(|i| store.get_u32_raw(v_rec, 8 + 4 * i))
                        .collect();
                    for elm_rec in elm_recs {
                        let elem = DbRef {
                            store_nr,
                            rec: elm_rec,
                            pos: 8,
                        };
                        self.read_data(&elem, elem_tp, little_endian, data);
                    }
                }
                Parts::Sorted(_, _)
                | Parts::Ordered(_, _)
                | Parts::Hash(_, _)
                | Parts::Index(_, _)
                | Parts::Radix(_, _)
                | Parts::Trie(_, _) => panic!(
                    "binary I/O not supported for type '{}': it contains a collection field \
                     with store-internal references that cannot be serialized",
                    self.types[tp as usize].name
                ),
                // Stored DbRef pointer is store-internal — same restriction as
                // collection fields, can't be serialised across machines.
                Parts::DbRef => panic!(
                    "binary I/O not supported for type '{}': stored DbRef \
                     pointers are store-internal and cannot be serialised",
                    self.types[tp as usize].name
                ),
                // P213: child-record pointer is store-internal; closures
                // can't be serialised across machines either.
                Parts::ChildRec(_) => panic!(
                    "binary I/O not supported for type '{}': child-record \
                     pointers (closures) are store-internal and cannot be \
                     serialised",
                    self.types[tp as usize].name
                ),
                Parts::Base => unreachable!(
                    "Parts::Base should never appear as a field type in read_data \
                     (type: {})",
                    self.types[tp as usize].name
                ),
            },
        }
    }

    /// Return the number of bytes that `read_data` will append for the given type.
    /// Returns 0 for types whose binary size is variable (text) or unsupported (collections).
    pub(crate) fn binary_size(&self, tp: u16) -> usize {
        match tp {
            2 | 6 => 4,     // single, character
            0 | 1 | 3 => 8, // integer (post-2c i64), long, float
            4 => 1,         // boolean
            5 => 0,         // text: variable length
            _ => match &self.types[tp as usize].parts {
                Parts::Struct(s) | Parts::EnumValue(_, s) => s
                    .iter()
                    .filter(|f| f.name != "enum" && f.position != u16::MAX)
                    .map(|f| self.binary_size(f.content))
                    .sum(),
                Parts::Enum(_) | Parts::Byte(_, _) => 1,
                Parts::Short(_, _) | Parts::ShortRaw(_, _) => 2,
                Parts::Int(_, _) | Parts::IntRaw(_, _) => 4,
                _ => 0,
            },
        }
    }

    /// # Panics
    /// If `data` does not contain enough bytes for the given type.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn write_data(&mut self, r: &DbRef, tp: u16, little_endian: bool, data: &[u8]) {
        let store = &mut self.allocations[r.store_nr as usize];
        match tp {
            0 => {
                // integer (i64 post-2c)
                let d = data[0..8].try_into().unwrap();
                let v = if little_endian {
                    i64::from_le_bytes(d)
                } else {
                    i64::from_be_bytes(d)
                };
                store.set_int(r.rec, r.pos, v);
            }
            6 => {
                let d = data[0..4].try_into().unwrap();
                let v = if little_endian {
                    u32::from_le_bytes(d)
                } else {
                    u32::from_be_bytes(d)
                };
                store.set_u32_raw(r.rec, r.pos, v);
            }
            1 => {
                // long
                let d = data[0..8].try_into().unwrap();
                let v = if little_endian {
                    i64::from_le_bytes(d)
                } else {
                    i64::from_be_bytes(d)
                };
                store.set_long(r.rec, r.pos, v);
            }
            2 => {
                // single
                let d = data[0..4].try_into().unwrap();
                let v = if little_endian {
                    f32::from_le_bytes(d)
                } else {
                    f32::from_be_bytes(d)
                };
                store.set_single(r.rec, r.pos, v);
            }
            3 => {
                // float
                let d = data[0..8].try_into().unwrap();
                let v = if little_endian {
                    f64::from_le_bytes(d)
                } else {
                    f64::from_be_bytes(d)
                };
                store.set_float(r.rec, r.pos, v);
            }
            4 => {
                // boolean
                let v = data[0];
                store.set_byte(r.rec, r.pos, 0, i32::from(v));
            }
            5 => {
                // text: UTF-8 only; bytes that are not leave the field as it was
                let Ok(v) = std::str::from_utf8(data) else {
                    return;
                };
                let s = store.set_str(v);
                store.set_u32_raw(r.rec, r.pos, s);
            }
            _ => match self.types[tp as usize].parts.clone() {
                Parts::Struct(s) | Parts::EnumValue(_, s) => {
                    let mut offset = 0usize;
                    for f in &s {
                        if f.name == "enum" || f.position == u16::MAX {
                            continue;
                        }
                        let field_r = DbRef {
                            store_nr: r.store_nr,
                            rec: r.rec,
                            pos: r.pos + u32::from(f.position),
                        };
                        self.write_data(&field_r, f.content, little_endian, &data[offset..]);
                        offset += self.binary_size(f.content);
                    }
                }
                // A byte that names no variant reads as null: 1 to the variant count name one.
                Parts::Enum(values) => {
                    let named = usize::from(data[0]) <= values.len();
                    store.set_byte(r.rec, r.pos, 0, if named { i32::from(data[0]) } else { 0 });
                }
                // @FR-L-Narrow-Decode — the file bytes are the VALUE modulo the width; the one
                // value in the declared range `[min, min + 2^bits)` they name is the one stored.
                // A `u16` reads 40000 from 0x9C40, an `i16` -25536 (loft#2757: the decode was
                // signed for every 2-byte type, so a `u16` from 32768 up fell out of range).
                Parts::Byte(min, _) => {
                    store.set_byte(r.rec, r.pos, min, wire_value(i32::from(data[0]), min, 8));
                }
                Parts::Short(min, _) => {
                    let v = wire_value(i32::from(short_from(data, little_endian)), min, 16);
                    store.set_short(r.rec, r.pos, min, v);
                }
                Parts::ShortRaw(from, _) => {
                    let v = wire_value(i32::from(short_from(data, little_endian)), from, 16);
                    store.set_i16_raw(r.rec, r.pos, from, v);
                }
                Parts::Int(_, _) => {
                    let d: [u8; 4] = data[0..4].try_into().unwrap();
                    let v = if little_endian {
                        i32::from_le_bytes(d)
                    } else {
                        i32::from_be_bytes(d)
                    };
                    store.set_i32_raw(r.rec, r.pos, v);
                }
                Parts::IntRaw(_, _) => {
                    let d: [u8; 4] = data[0..4].try_into().unwrap();
                    let v = if little_endian {
                        u32::from_le_bytes(d)
                    } else {
                        u32::from_be_bytes(d)
                    };
                    store.set_u32_raw(r.rec, r.pos, v);
                }
                Parts::Vector(elem_tp) => {
                    // Two widths (@C138): the STRIDE in the store, which carries
                    // `@FR-L-Align`'s padding, and the element's WIRE width, its fields one
                    // after another.  They agree for a scalar and differ for a padded record.
                    let elem_size = u32::from(self.size(elem_tp));
                    let wire = match self.binary_size(elem_tp) {
                        0 => elem_size as usize,
                        w => w,
                    };
                    if elem_size == 0 {
                        return;
                    }
                    let n_elems = data.len() / wire;
                    for i in 0..n_elems {
                        let elem_ref = vector::vector_append(r, elem_size, &mut self.allocations);
                        let slice = &data[i * wire..(i + 1) * wire];
                        self.write_data(&elem_ref, elem_tp, little_endian, slice);
                        vector::vector_finish(r, &mut self.allocations);
                    }
                }
                Parts::Array(_)
                | Parts::Sorted(_, _)
                | Parts::Ordered(_, _)
                | Parts::Hash(_, _)
                | Parts::Index(_, _)
                | Parts::Radix(_, _)
                | Parts::Trie(_, _) => panic!(
                    "binary I/O not supported for type '{}': it contains a collection field \
                     with store-internal references that cannot be serialized",
                    self.types[tp as usize].name
                ),
                // Stored DbRef pointer is store-internal (see `read_data`'s DbRef arm).
                Parts::DbRef => panic!(
                    "binary I/O not supported for type '{}': stored DbRef \
                     pointers are store-internal and cannot be serialised",
                    self.types[tp as usize].name
                ),
                // P213: see read_data's ChildRec arm.
                Parts::ChildRec(_) => panic!(
                    "binary I/O not supported for type '{}': child-record \
                     pointers (closures) are store-internal and cannot be \
                     serialised",
                    self.types[tp as usize].name
                ),
                Parts::Base => unreachable!(
                    "Parts::Base should never appear as a field type in write_data \
                     (type: {})",
                    self.types[tp as usize].name
                ),
            },
        }
    }

    // Native + `wasm32-wasip2` (WASI filesystem via `--dir` preopens): std::fs works under
    // wasip2, so this implementation covers `target_os = "wasi"` too — the
    // wasm-unknown stub would answer every exists()/file() there as missing.
    #[cfg(not(host_fs))]
    pub fn get_file(&mut self, file: &DbRef) -> bool {
        if file.rec == 0 {
            return false;
        }
        // #255 / @PLN9: re-home a relative path against the program anchor.
        // Resolve read-only first (drops the borrow), then re-borrow mutably
        // for fill_file.  The original path stays in the struct's `.path` field.
        let raw = {
            let store = self.store(file);
            store
                .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                .to_owned()
        };
        // `@FR-Path-Refuse` — a refused path is absent.
        let Some(resolved) = self.resolve_path(&raw) else {
            fill_absent(self.store_mut(file), file);
            return false;
        };
        let store = self.store_mut(file);
        fill_file(&crate::file_access::at(&resolved), store, file)
    }

    /// FS-E: ask the JS host for the metadata.  Both browser shells arrive
    /// here — the wasm-bindgen bundle and, since loft#851, `--html`.
    #[cfg(host_fs)]
    pub fn get_file(&mut self, file: &DbRef) -> bool {
        if file.rec == 0 {
            return false;
        }
        let file_path = {
            let store = self.store_mut(file);
            store
                .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                .to_owned()
        };
        let store = self.store_mut(file);
        store.set_long(file.rec, file.pos + 8, i64::MIN);
        store.set_long(file.rec, file.pos + 16, i64::MIN);
        if crate::wasm::host_fs_is_dir(&file_path) {
            store.set_long(file.rec, file.pos, i64::MIN);
            store.set_byte(file.rec, file.pos + 32, 0, Format::Directory as i32);
            true
        } else if crate::wasm::host_fs_is_file(&file_path) {
            let sz = crate::wasm::host_fs_file_size(&file_path);
            store.set_long(file.rec, file.pos, sz.max(0));
            store.set_byte(file.rec, file.pos + 32, 0, Format::TextFile as i32);
            true
        } else if crate::wasm_assets::asset_exists(&file_path) {
            // A PNG `--html` auto-discovered beside the entry file is not in
            // the host filesystem — JS owns its decoded bytes — but it must
            // still report as `TextFile` (size 0) or `file().png()` never
            // reaches the imaging bridge.  Asked AFTER the host so a page that
            // writes over the name gets its own bytes back, matching the
            // delta-wins-over-base rule of the page filesystem.
            // No-op (`false`) on the wasm-bindgen bundle, which has no asset table.
            store.set_long(file.rec, file.pos, 0);
            store.set_byte(file.rec, file.pos + 32, 0, Format::TextFile as i32);
            true
        } else {
            fill_absent(store, file);
            false
        }
    }

    /// The size of a `File` record as the layout assigns it — the stride of a `files()` listing.
    /// Read from the type table rather than written down: `@FR-L-Align` (@C138) pads a record
    /// to its alignment, and a stride copied by hand went stale the day the layout changed.
    fn file_record_size(&self) -> u32 {
        u32::from(self.size(self.name("File")))
    }

    #[cfg(not(host_fs))]
    pub fn get_dir(&mut self, file_path: &str, result: &DbRef) -> bool {
        // #255 / @PLN9: re-home a relative dir path against the program anchor.
        let Some(resolved) = self.resolve_path(file_path) else {
            return false;
        };
        if let Ok(entries) = crate::file_access::read_dir(crate::file_access::at(&resolved)) {
            let vector = DbRef {
                store_nr: result.store_nr,
                rec: result.rec,
                pos: result.pos,
            };
            // `@FR-Path-Sep` — the portable form, as every path loft gives a program: parsed by
            // the host's rules, so a Unix filename that legitimately holds a backslash is not
            // split into a fake two-segment path.  `@FR-Path-Utf8` — a name that is not text
            // is listed with U+FFFD, and two such names that show alike are two entries, so
            // the listing is a list (already sorted), never a map keyed by the shown name.
            let res: Vec<(String, crate::file_access::PathText)> = entries
                .into_iter()
                .map(|entry| (entry.for_program().portable(), entry))
                .collect();
            for (name, entry) in res {
                let elm =
                    vector::vector_append(&vector, self.file_record_size(), &mut self.allocations);
                let store = self.store_mut(result);
                let name_pos = store.set_str(&name) as i32;
                store.set_u32_raw(elm.rec, elm.pos + 24, name_pos as u32);
                store.set_i32_raw(elm.rec, elm.pos + 28, i32::MIN);
                // Initialize current and next to null (i64::MIN) so they're not shown
                store.set_long(elm.rec, elm.pos + 8, i64::MIN);
                store.set_long(elm.rec, elm.pos + 16, i64::MIN);
                vector::vector_finish(&vector, &mut self.allocations);
                let store = self.store_mut(result);
                // An unstat-able entry (e.g. a dangling symlink) is already a
                // well-formed `NotExists` element by `fill_file`'s own error
                // path; keep listing — a mid-loop abort silently dropped every
                // entry sorting after it.
                fill_file(&entry, store, &elm);
            }
        }
        true
    }

    #[cfg(host_fs)]
    pub fn get_dir(&mut self, file_path: &str, result: &DbRef) -> bool {
        // FS-E: list directory entries from JS host bridge.
        let mut entries = crate::wasm::host_fs_list_dir(file_path);
        entries.sort();
        let vector = DbRef {
            store_nr: result.store_nr,
            rec: result.rec,
            pos: result.pos,
        };
        for name in entries {
            let full = format!("{file_path}/{name}");
            let elm =
                vector::vector_append(&vector, self.file_record_size(), &mut self.allocations);
            let store = self.store_mut(result);
            let name_pos = store.set_str(&full) as i32;
            store.set_u32_raw(elm.rec, elm.pos + 24, name_pos as u32);
            store.set_i32_raw(elm.rec, elm.pos + 28, i32::MIN);
            store.set_long(elm.rec, elm.pos + 8, i64::MIN);
            store.set_long(elm.rec, elm.pos + 16, i64::MIN);
            // Fill metadata for this entry.
            let is_dir = crate::wasm::host_fs_is_dir(&full);
            let is_file = crate::wasm::host_fs_is_file(&full);
            let store = self.store_mut(result);
            if is_dir {
                store.set_long(elm.rec, elm.pos, i64::MIN);
                store.set_byte(elm.rec, elm.pos + 32, 0, 4); // Directory
            } else if is_file {
                let sz = crate::wasm::host_fs_file_size(&full);
                store.set_long(elm.rec, elm.pos, sz.max(0));
                store.set_byte(elm.rec, elm.pos + 32, 0, 1); // TextFile
            } else {
                store.set_byte(elm.rec, elm.pos + 32, 0, 5); // NotExists
            }
            vector::vector_finish(&vector, &mut self.allocations);
        }
        true
    }

    /**
    Read the binary data from a png image.
    # Panics
    On file system problems
    */
    #[cfg(feature = "png")]
    pub fn get_png(&mut self, file_path: &str, result: &DbRef) -> bool {
        // #255 / @PLN9: re-home against the program anchor.  Outside the project
        // reads as absent, like any other file (loft#708).
        let Some(resolved) = self.resolve_path(file_path) else {
            return false;
        };
        let store = self.store_mut(result);
        if let Ok((img, width, height)) = crate::png_store::read(&resolved, store) {
            if let Some(name) = crate::file_access::at(&resolved).file_name() {
                let name_pos = store.set_str(name);
                store.set_u32_raw(result.rec, result.pos, name_pos);
                store.set_int(result.rec, result.pos + 4, i64::from(width));
                store.set_int(result.rec, result.pos + 8, i64::from(height));
                store.set_u32_raw(result.rec, result.pos + 12, img);
                true
            } else {
                false
            }
        } else {
            false
        }
    }

    #[cfg(not(feature = "png"))]
    #[allow(clippy::unused_self)]
    pub fn get_png(&mut self, _file_path: &str, _result: &DbRef) -> bool {
        false
    }

    /// Write `v` as UTF-8 text to `file`.  Returns whether the OS write
    /// succeeded — `false` on a failed create (perm denied, bad path) or a
    /// failed `write_all` (disk full, closed handle) — so the `write` builtin can
    /// surface a `FileResult` instead of swallowing the failure (H3).
    pub fn write_file(&mut self, file: &DbRef, v: &str) -> bool {
        #[cfg(host_fs)]
        {
            // FS-E: write text content via JS host bridge (best-effort; the host
            // shim does not return a status, so a browser write reports success).
            let file_path = {
                let s = self.store_mut(file);
                s.get_str(s.get_u32_raw(file.rec, file.pos + 24)).to_owned()
            };
            crate::wasm::host_fs_write_text(&file_path, v);
            true
        }
        #[cfg(not(host_fs))]
        {
            let f_nr = self.files.len() as i32;
            // #255 / @PLN9: resolve against the program anchor before borrowing
            // the store mutably.
            let resolved = {
                let s = self.store(file);
                let raw = s.get_str(s.get_u32_raw(file.rec, file.pos + 24)).to_owned();
                self.resolve_path(&raw)
            };
            // `@FR-Path-Refuse` — a refused path is not created.
            let Some(resolved_name) = resolved else {
                return false;
            };
            let s = self.store_mut(file);
            let mut file_ref = s.get_i32_raw(file.rec, file.pos + 28);
            let raw_next = s.get_long(file.rec, file.pos + 16);
            if file_ref == i32::MIN {
                // Read-write, so a read through the same `File` after it sees what was
                // written (loft#1861: `File::create` opened it write-only, and the read
                // answered nothing on both backends).
                match crate::file_access::open_with(
                    crate::file_access::at(&resolved_name),
                    std::fs::OpenOptions::new()
                        .read(true)
                        .write(true)
                        .create(true)
                        .truncate(true),
                ) {
                    Ok(f) => {
                        s.set_i32_raw(file.rec, file.pos + 28, f_nr);
                        self.files
                            .push(Some(crate::database::loft_file::LoftFile::new(f)));
                        file_ref = f_nr;
                    }
                    Err(e) => {
                        // A failed create must NOT leave a dangling ref —
                        // indexing self.files with it panicked (CI-caught on
                        // a Windows runner with a transient FS refusal).
                        // Warn and skip the write (the recoverable-fault
                        // posture); the next write retries the create.
                        crate::loft_eprintln!(
                            "loft: cannot create a file for writing: {e} — write skipped"
                        );
                        return false;
                    }
                }
            }
            let Some(Some(f)) = self.files.get_mut(file_ref as usize) else {
                return false;
            };
            // The write lands where the program's position is (`f#next`), as `+=` and a
            // read do, and leaves `#index`/`#next` around what it wrote.
            if raw_next != i64::MIN && f.seek(SeekFrom::Start(raw_next as u64)).is_err() {
                return false;
            }
            let Ok(start) = f.stream_position() else {
                return false;
            };
            if f.write_all(v.as_bytes()).is_err() {
                return false;
            }
            let s = self.store_mut(file);
            s.set_long(file.rec, file.pos + 8, start as i64);
            s.set_long(file.rec, file.pos + 16, (start + v.len() as u64) as i64);
            true
        }
    }

    /// List the entry NAMES of directory `path` as a `vector<text>` (base
    /// names, not full paths — matching the `host_fs_list_dir` host shape).
    /// Entries are sorted for a deterministic order.  Returns an empty vector
    /// when the path is not a readable directory.  Drives the `list_dir`
    /// builtin on both backends via its `#rust` template.
    #[must_use]
    pub fn fs_list_dir(&mut self, path: &str) -> DbRef {
        // #255 / @PLN9: re-home a relative dir path against the program anchor.
        // Outside the project reads as absent — the same NULL a missing
        // directory gives (loft#708).
        let Some(resolved) = self.resolve_path(path) else {
            return DbRef::NULL;
        };
        // @PLN102 H4 — a MISSING / non-directory path lists as NULL (the null
        // vector), distinct from an EMPTY-but-present directory (a length-0 vector).
        #[cfg(host_fs)]
        let names: Option<Vec<String>> = {
            // The host bridge can't cheaply distinguish empty-vs-missing here; treat
            // a non-directory as absent via the is-dir probe.
            if crate::wasm::host_fs_is_dir(&resolved) {
                Some(crate::wasm::host_fs_list_dir(&resolved))
            } else {
                None
            }
        };
        #[cfg(not(host_fs))]
        // Only the final path component; `@FR-Path-Utf8` — a name that is not text is listed
        // with U+FFFD in its place.
        let names: Option<Vec<String>> =
            crate::file_access::read_dir(crate::file_access::at(&resolved))
                .ok()
                .map(|entries| {
                    entries
                        .iter()
                        .filter_map(|e| e.file_name().map(str::to_owned))
                        .collect()
                });
        let Some(mut names) = names else {
            return DbRef::NULL;
        };
        names.sort();
        self.text_vector(&names)
    }

    /// Read the entire file `path` as a `vector<u8>`.  Returns an empty vector
    /// on a missing file / IO error / non-regular path.  Binary-exact: a
    /// non-UTF-8 blob round-trips byte-for-byte through `fs_write_bytes`.
    /// Drives the `read_bytes` builtin on both backends via its `#rust`
    /// template.
    #[must_use]
    pub fn fs_read_bytes(&mut self, path: &str) -> DbRef {
        // #255 / @PLN9: re-home against the program anchor.  Outside the
        // project reads as absent — the same NULL a missing file gives
        // (loft#708).
        let Some(resolved) = self.resolve_path(path) else {
            return DbRef::NULL;
        };
        // @PLN102 H4 — a MISSING / unreadable file reads as NULL (the null vector),
        // distinct from an EMPTY-but-present file (a length-0 vector).  `None` is the
        // absent case; `Some(v)` (possibly empty) is a real read.
        // The WHOLE file, so the host's per-path cursor must not be consulted:
        // `host_fs_read_bytes` reads `n` bytes FROM the cursor, and after any
        // preceding write that cursor sits at the end — which read back zero
        // bytes from a file that had just been written (loft#851's probe cell E).
        // `host_fs_read_binary` answers the file, and `None` iff it is absent,
        // which is also the distinction the size probe was standing in for.
        #[cfg(host_fs)]
        let data: Option<Vec<u8>> = crate::wasm::host_fs_read_binary(&resolved);
        // A vector counts its elements in 32 bits: a file with more bytes than that is refused
        // by its size, before a byte of it is read — the capacity check refuses the count held
        // at the largest one, as it does below for a file that grew while it was read.
        #[cfg(not(host_fs))]
        if crate::file_access::metadata(crate::file_access::at(&resolved))
            .is_ok_and(|m| m.len() > u64::from(u32::MAX))
        {
            let _ = vector::checked_vec_cap(u32::MAX, 1);
        }
        #[cfg(not(host_fs))]
        let data: Option<Vec<u8>> =
            crate::file_access::read(crate::file_access::at(&resolved)).ok();
        let Some(data) = data else { return DbRef::NULL };
        // Owning field is a 4-byte vector pointer; the inner record holds the
        // bytes one-per-element (length at offset 4, payload at offset 8).
        let vec = self.database(4);
        // A vector counts its elements in 32 bits.  A file with more bytes than that is not
        // cut to fit: the count is held at the largest one, which the capacity check in
        // `alloc_vector_from_bytes` refuses by name, as the compiled build does.
        let count = u32::try_from(data.len()).unwrap_or(u32::MAX);
        let rec = vector::alloc_vector_from_bytes(self.store_mut(&vec), 1, count, &data);
        self.store_mut(&vec).set_u32_raw(vec.rec, vec.pos, rec);
        vec
    }

    /// Write `bytes` (a `vector<u8>`) to file `path`, truncating any existing
    /// content.  Returns `true` on success.  The inverse of `fs_read_bytes`;
    /// the pair round-trips a non-UTF-8 blob byte-for-byte.  Drives the
    /// `write_bytes` builtin on both backends via its `#rust` template.
    /// @PLN174 F2 — `file_map`: the file's bytes served through a FOREIGN store, a read-only
    /// mapping the store owns until the handle is freed — no copy into a store, and every
    /// read op serves the vector as it serves any `vector<u8>`.  A missing or unreadable
    /// file answers null, as `read_bytes` does; an empty file is the empty vector (an empty
    /// mapping is an error to the OS), and a target without a mapping takes the copy.  The
    /// mapping trusts other programs not to change the file while the vector lives (@C197).
    #[must_use]
    pub fn fs_file_map(&mut self, path: &str) -> DbRef {
        #[cfg(all(feature = "mmap", not(host_fs)))]
        {
            let Some(resolved) = self.resolve_path(path) else {
                return DbRef::NULL;
            };
            let Ok(file) = crate::file_access::open(crate::file_access::at(&resolved)) else {
                return DbRef::NULL;
            };
            let Ok(meta) = file.metadata() else {
                return DbRef::NULL;
            };
            let Ok(len) = u32::try_from(meta.len()) else {
                return DbRef::NULL;
            };
            if len == 0 || !meta.is_file() {
                return self.fs_read_bytes(path);
            }
            // SAFETY: the mapping is read-only and lives in the store's owner for as long as
            // any reference into the store does; a writer changing the file underneath is the
            // hazard every mapped file has (`Store::open` accepts the same one).
            let Ok(map) = (unsafe { memmap2::Mmap::map(&file) }) else {
                return DbRef::NULL;
            };
            let base = map.as_ptr();
            self.foreign_vector(base, len, 1, crate::store::ForeignOwner::Map(map))
        }
        #[cfg(not(all(feature = "mmap", not(host_fs))))]
        {
            self.fs_read_bytes(path)
        }
    }

    #[must_use]
    pub fn fs_write_bytes(&mut self, path: &str, bytes: DbRef) -> bool {
        // #255 / @PLN9: re-home against the program anchor.  A path `file()`
        // reports absent must not be creatable here (loft#708); `false` is the
        // documented failure answer.
        let Some(resolved) = self.resolve_path(path) else {
            return false;
        };
        // Read the byte payload out of the `vector<u8>` (same layout
        // `text_from_bytes_native` reads): inner record at (bytes.rec,
        // bytes.pos), live length at offset 4, payload from offset 8.
        let length = vector::length_vector(&bytes, &self.allocations);
        let data: Vec<u8> = if bytes.rec == 0 || bytes.pos == 0 || length == 0 {
            Vec::new()
        } else {
            let store = self.store(&bytes);
            let vec_rec = store.get_u32_raw(bytes.rec, bytes.pos);
            if vec_rec == 0 {
                Vec::new()
            } else {
                // A READ of the payload: `bytes_of` serves a mapped file's bytes too, where
                // the mutable `buffer` has none to give (@PLN174).
                store.bytes_of(vec_rec)[..length as usize].to_vec()
            }
        };
        // Truncating, so this is `write_binary` and not the cursor-relative
        // `write_bytes` — that one appends at wherever the path's cursor was
        // left, which neither replaces the old content nor starts at 0.  The
        // native arm below is `std::fs::write`, whose contract this matches.
        #[cfg(host_fs)]
        {
            crate::wasm::host_fs_write_binary(&resolved, &data) == 0
        }
        #[cfg(not(host_fs))]
        {
            crate::file_access::write(crate::file_access::at(&resolved), &data).is_ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Issue 59: `read_data Parts::Struct` must use `r.pos + f.position` for every
    /// field, not `r.pos` for all fields.  Without the fix both fields serialise the same
    /// value (the first field is read twice).
    #[test]
    fn read_data_struct_field_positions() {
        let mut stores = Stores::new();
        // Define struct Pair { a: integer, b: integer }
        let pair_tp = stores.structure("Pair", -1);
        stores.field(pair_tp, "a", 0); // integer
        stores.field(pair_tp, "b", 0); // integer
        stores.finish();

        // Allocate a record big enough for two 8-byte integers (post-2c).
        //   word 0: header
        //   field a at db.pos + 0  (struct-position 0)
        //   field b at db.pos + 8  (struct-position 8, post-2c integer stride)
        let db = stores.database(4);
        {
            let s = &mut stores.allocations[db.store_nr as usize];
            s.set_int(db.rec, db.pos, 10); // a = 10
            s.set_int(db.rec, db.pos + 8, 20); // b = 20 — integer is 8B post-2c
        }

        let mut data = Vec::new();
        stores.read_data(&db, pair_tp, true, &mut data);

        assert_eq!(data.len(), 16, "Pair binary size: 2 × i64 = 16 bytes");
        let a_val = i64::from_le_bytes(data[0..8].try_into().unwrap());
        let b_val = i64::from_le_bytes(data[8..16].try_into().unwrap());
        assert_eq!(a_val, 10, "field a should be 10");
        assert_eq!(b_val, 20, "field b should be 20 (was 10 before fix)");
    }

    /// Issue 59: `write_data Parts::Struct` must use `r.pos + f.position` for every
    /// field and advance the data-slice offset between fields.
    #[test]
    fn write_data_struct_field_positions() {
        let mut stores = Stores::new();
        let pair_tp = stores.structure("Pair", -1);
        stores.field(pair_tp, "a", 0);
        stores.field(pair_tp, "b", 0);
        stores.finish();

        let db = stores.database(4);
        // Write [a=77_le, b=99_le] into the struct — post-2c integer = 8B
        let bytes: Vec<u8> = {
            let mut v = 77i64.to_le_bytes().to_vec();
            v.extend_from_slice(&99i64.to_le_bytes());
            v
        };
        stores.write_data(&db, pair_tp, true, &bytes);

        let s = &stores.allocations[db.store_nr as usize];
        let a_val = s.get_int(db.rec, db.pos);
        let b_val = s.get_int(db.rec, db.pos + 8);
        assert_eq!(a_val, 77, "field a should be 77");
        assert_eq!(b_val, 99, "field b should be 99 (was 77 before fix)");
    }
}
