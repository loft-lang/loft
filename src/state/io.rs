// Copyright (c) 2024-2025 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I66 — Bytecode VM / executor

use super::{State, new_ref, size_ref};
use crate::database::{Parts, ShowDb};
use crate::keys::{Content, DbRef, Key};
use crate::{btree, hash, vector};
#[cfg(not(host_fs))]
use std::fs::OpenOptions;
#[cfg(not(host_fs))]
use std::io::{Read, Seek, SeekFrom, Write};

impl State {
    /**
    Read data from a file
    # Panics
    When the reading was incorrect.
    */
    pub fn get_file_text(&mut self) {
        let r = self.get_stack::<DbRef>();
        let file = self.get_stack::<DbRef>();
        if file.rec == 0 {
            return;
        }
        #[cfg(host_fs)]
        {
            // FS-B: read entire file via JS host bridge.
            let file_path = {
                let store = self.database.store(&file);
                store
                    .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                    .to_owned()
            };
            // Consult the page's files first — `compile_and_run` hands the run every
            // file passed to the playground/gallery (the program's bundled data,
            // `Stores::page_files`).  Without this, runtime `file("x").content()` only hit the
            // JS `fs_read_text` host bridge, which the browser playground does not provide →
            // empty string (the lexer already reads source/lib files from them, but the
            // runtime read did not).  A real host with no entry for the path still falls
            // through to its `host_fs_read_text` bridge, so live-FS hosts are unaffected.
            let given = self
                .database
                .page_files
                .as_ref()
                .and_then(|f| f.get(&file_path).cloned());
            let buf = self.database.store_mut(&r).addr_mut::<String>(r.rec, r.pos);
            if let Some(text) = given {
                *buf = text;
            } else if let Some(text) = crate::wasm::host_fs_read_text(&file_path) {
                *buf = text;
            }
        }
        // Everything else has a real filesystem: native, and `wasm32-wasip2`
        // through its `--dir` preopens.  `--html` (`wasm32-unknown-unknown`)
        // takes the `host_fs` bridge above instead (loft#851).
        #[cfg(not(host_fs))]
        {
            let store = self.database.store(&file);
            let raw_path = store
                .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                .to_owned();
            // #255: re-home a relative path against the program anchor.
            let path_string = self.database.resolve_path(&raw_path);
            let buf = self.database.store_mut(&r).addr_mut::<String>(r.rec, r.pos);
            // One home for the read and its warning, shared with native codegen's
            // `OpGetFileText` (loft#829).  A refused path reads as no text
            // (`@FR-Path-Refuse`, logged by `resolve_path`).
            match path_string {
                Some(p) => crate::fs_ops::read_file_text_into(&p, buf),
                None => buf.clear(),
            }
        }
    }

    /// Assemble the raw bytes to write for `val` of type `db_tp`.
    /// Shared by the native and WASM write paths.
    fn assemble_write_data(&self, val: DbRef, db_tp: u16, little_endian: bool) -> Vec<u8> {
        let mut data = Vec::new();
        if self.database.is_text_type(db_tp) {
            let store = self.database.store(&val);
            let s: &String = store.addr::<String>(val.rec, val.pos);
            data.extend_from_slice(s.as_bytes());
        } else if matches!(
            &self.database.types[db_tp as usize].parts,
            Parts::Byte(_, _)
                | Parts::Short(_, _)
                | Parts::ShortRaw(_, _)
                | Parts::Int(_, _)
                | Parts::IntRaw(_, _)
        ) {
            // @FR-L-Narrow classifies the width; the ENCODING here is deliberately not the
            // one that rule's field form uses, so this site must not be folded onto
            // `write_narrow_value` however alike the two type lists look.
            // Narrow-integer values sit in an 8B variable slot stored raw as i64
            // (OpPutInt), not via the +1-encoded Parts::Byte/Short encoding that
            // structs use (nor the i32::MIN null sentinel of Parts::Int).
            // Read the raw i64 and serialise directly.
            let v = self.database.store(&val).get_int(val.rec, val.pos);
            match &self.database.types[db_tp as usize].parts {
                Parts::Byte(_, _) => data.push(v as u8),
                Parts::Short(_, _) | Parts::ShortRaw(_, _) => {
                    let b = if little_endian {
                        (v as u16).to_le_bytes()
                    } else {
                        (v as u16).to_be_bytes()
                    };
                    data.extend_from_slice(&b);
                }
                Parts::Int(_, _) => {
                    let b = if little_endian {
                        (v as i32).to_le_bytes()
                    } else {
                        (v as i32).to_be_bytes()
                    };
                    data.extend_from_slice(&b);
                }
                Parts::IntRaw(_, _) => {
                    let b = if little_endian {
                        (v as u32).to_le_bytes()
                    } else {
                        (v as u32).to_be_bytes()
                    };
                    data.extend_from_slice(&b);
                }
                _ => unreachable!(),
            }
        } else if let Parts::Vector(elem_tp) = &self.database.types[db_tp as usize].parts {
            let elem_tp = *elem_tp;
            let vec_ref = self.database.store(&val).read::<DbRef>(val.rec, val.pos);
            let (v_ptr, store_nr) = {
                let store = self.database.store(&vec_ref);
                (
                    store.get_u32_raw(vec_ref.rec, vec_ref.pos),
                    vec_ref.store_nr,
                )
            };
            if v_ptr != 0 {
                let length = self.database.allocations[store_nr as usize].get_u32_raw(v_ptr, 4);
                self.database.write_vector_payload(
                    store_nr,
                    v_ptr,
                    length,
                    elem_tp,
                    little_endian,
                    &mut data,
                );
            }
        } else if matches!(
            &self.database.types[db_tp as usize].parts,
            Parts::Struct(_) | Parts::EnumValue(_, _)
        ) {
            // @PLN85 p9: like the Vector arm, a struct's RECORD DbRef is stored in
            // the slot `val` refs — deref it and serialise the RECORD's fields.
            // Serialising `val` directly read the DbRef bytes AS fields and wrote
            // them (garbage) to the file; the read then filled the reader's record
            // with that garbage.  Native derefs (FileVal for DbRef); this was the
            // interp-only write half of the same defect.
            let rec_ref = self.database.store(&val).read::<DbRef>(val.rec, val.pos);
            self.database
                .read_data(&rec_ref, db_tp, little_endian, &mut data);
        } else {
            self.database
                .read_data(&val, db_tp, little_endian, &mut data);
        }
        data
    }

    #[expect(clippy::too_many_lines, reason = "inherited")]
    pub fn write_file(&mut self) {
        let val = self.get_stack::<DbRef>();
        let file = self.get_stack::<DbRef>();
        let db_tp = self.code::<u16>();
        if file.rec == 0 {
            return;
        }
        let format = self
            .database
            .store(&file)
            .get_byte(file.rec, file.pos + 32, 0);
        // format: 1=TextFile, 2=LittleEndian, 3=BigEndian, 5=NotExists (default to TextFile).
        if format != 1 && format != 5 && format != 2 && format != 3 {
            return;
        }
        let little_endian = format == 2;
        let raw_next = self.database.store(&file).get_long(file.rec, file.pos + 16);
        // `+=` is append-only: when the user has not explicitly set
        // `f#next = N`, the write position is the current end of file
        // so successive `f += …` calls append (consistent with
        // `vector += [elem]` / `text += "more"`).  An explicit
        // `f#next = N` still overwrites at offset N.  Call
        // `f.set_file_size(0)` before the first write to truncate.
        let next_pos = if raw_next == i64::MIN {
            #[cfg(host_fs)]
            {
                let file_path = {
                    let store = self.database.store(&file);
                    store
                        .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                        .to_owned()
                };
                let sz = crate::wasm::host_fs_file_size(&file_path);
                if sz < 0 { 0 } else { sz }
            }
            #[cfg(not(host_fs))]
            {
                let path = {
                    let store = self.database.store(&file);
                    store
                        .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                        .to_owned()
                };
                // #255 / @PLN9: re-home against the program anchor.
                let path = self.database.resolve_path(&path);
                path.map_or(0, |p| {
                    crate::file_access::metadata(crate::file_access::at(&p))
                        .map_or(0, |m| m.len() as i64)
                })
            }
        } else {
            raw_next
        };
        self.database
            .store_mut(&file)
            .set_long(file.rec, file.pos + 8, next_pos);
        let data = self.assemble_write_data(val, db_tp, little_endian);
        let written = data.len();
        #[cfg(host_fs)]
        {
            // FS-C: seek to position then write; VirtFS writeBytes handles extension.
            let file_path = {
                let store = self.database.store(&file);
                store
                    .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                    .to_owned()
            };
            crate::wasm::host_fs_seek(&file_path, next_pos);
            crate::wasm::host_fs_write_bytes(&file_path, &data);
        }
        #[cfg(not(host_fs))]
        {
            let f_nr = self.database.files.len() as i32;
            let file_ref = self
                .database
                .store(&file)
                .get_i32_raw(file.rec, file.pos + 28);
            let file_ref = if file_ref == i32::MIN {
                let file_name = {
                    let store = self.database.store(&file);
                    store
                        .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                        .to_owned()
                };
                // #255 / @PLN9: re-home against the program anchor.
                let file_name = self.database.resolve_path(&file_name);
                // Open for read+write without truncating so that earlier
                // bytes are preserved.  Create the file if it does not
                // exist yet.  Explicit truncation happens via
                // `f.set_file_size(0)` (or `f#size = 0`).
                match file_name
                    .as_deref()
                    .ok_or_else(crate::file_access::path_refused)
                    .and_then(|n| {
                        crate::file_access::open_with(
                            crate::file_access::at(n),
                            OpenOptions::new()
                                .read(true)
                                .write(true)
                                .create(true)
                                .truncate(false),
                        )
                    }) {
                    Ok(mut f) => {
                        // Seek to the stored write position (end of file
                        // for default appends, explicit offset for
                        // `f#next = N`).
                        let _ = f.seek(SeekFrom::Start(next_pos as u64));
                        self.database
                            .store_mut(&file)
                            .set_i32_raw(file.rec, file.pos + 28, f_nr);
                        if format == 5 {
                            self.database
                                .store_mut(&file)
                                .set_byte(file.rec, file.pos + 32, 0, 1);
                        }
                        self.database
                            .files
                            .push(Some(crate::database::loft_file::LoftFile::new(f)));
                        f_nr
                    }
                    Err(e) => {
                        eprintln!("file open error: {e}");
                        return;
                    }
                }
            } else {
                // Handle already open: sync OS handle with stored next_pos so
                // the user can `f#next = N` to overwrite bytes in place.
                if let Some(f) = &mut self.database.files[file_ref as usize] {
                    let _ = f.seek(SeekFrom::Start(next_pos as u64));
                }
                file_ref
            };
            if let Some(f) = &mut self.database.files[file_ref as usize]
                && let Err(e) = f.write_all(&data)
            {
                eprintln!("file write error: {e}");
            }
        }
        self.database
            .store_mut(&file)
            .set_long(file.rec, file.pos + 16, next_pos + written as i64);
    }

    /// Dispatch read bytes into `val` of type `db_tp`.
    /// Shared by the native and WASM read paths.
    fn dispatch_read_data(
        &mut self,
        val: DbRef,
        db_tp: u16,
        little_endian: bool,
        data: Vec<u8>,
        n: usize,
    ) {
        // `data` holds the bytes the read GOT.  Fewer than asked for, or fewer than the
        // type's width (`#read(4) as integer`), leave the target as the read declared it —
        // null — as on `--native` (loft#1861: the zero-padded buffer was decoded as a value).
        let actual = data.len();
        let is_text = self.database.is_text_type(db_tp);
        if !is_text && actual < self.database.binary_size(db_tp) {
            return;
        }
        if is_text {
            // A text is UTF-8: bytes that are not leave it as the read declared it (empty), as
            // on `--native` and as `text_from_bytes` answers for them.
            let Ok(s) = String::from_utf8(data) else {
                return;
            };
            *self
                .database
                .store_mut(&val)
                .addr_mut::<String>(val.rec, val.pos) = s;
        } else if actual == n {
            if let Parts::Vector(_) = &self.database.types[db_tp as usize].parts {
                let vec_ref = self.database.store(&val).read::<DbRef>(val.rec, val.pos);
                self.database
                    .write_data(&vec_ref, db_tp, little_endian, &data);
            } else if matches!(
                &self.database.types[db_tp as usize].parts,
                Parts::Byte(_, _)
                    | Parts::Short(_, _)
                    | Parts::ShortRaw(_, _)
                    | Parts::Int(_, _)
                    | Parts::IntRaw(_, _)
            ) {
                // @FR-L-Narrow classifies the width; the raw-slot ENCODING below is not the
                // field form, so this is not a fold candidate — see the write twin above.
                // Narrow-integer reads (byte/short/int) target a u8/u16/i32
                // variable whose stack slot is 8 bytes (Phase 2c integer
                // width) and holds a raw i64 — not the +1-encoded form that
                // Parts::Byte/Short use in struct fields, nor the i32::MIN
                // null sentinel Parts::Int uses.  Decode the bytes into the
                // raw i64.  @PLN47 W2/W3: a SIGNED narrow type (`i8`/`i16`,
                // whose range `from` is negative) must sign-extend; an
                // unsigned one (`u8`/`u16`, `from >= 0`) zero-extends.  The
                // native backend reads these as `i16`/`i8` and lets the slot
                // type wrap; the interpreter holds a raw i64, so it must pick
                // the extension explicitly or a signed value read back as a
                // large positive (`-12345 as i16` → 53191) — a silent
                // corruption that diverged from native.
                let v: i64 = match &self.database.types[db_tp as usize].parts {
                    Parts::Byte(from, _) => {
                        if *from < 0 {
                            i64::from(data[0] as i8)
                        } else {
                            i64::from(data[0])
                        }
                    }
                    Parts::Short(from, _) | Parts::ShortRaw(from, _) => {
                        let d: [u8; 2] = data[0..2].try_into().unwrap();
                        let signed = *from < 0;
                        match (little_endian, signed) {
                            (true, true) => i64::from(i16::from_le_bytes(d)),
                            (true, false) => i64::from(u16::from_le_bytes(d)),
                            (false, true) => i64::from(i16::from_be_bytes(d)),
                            (false, false) => i64::from(u16::from_be_bytes(d)),
                        }
                    }
                    Parts::Int(_, _) => {
                        let d: [u8; 4] = data[0..4].try_into().unwrap();
                        if little_endian {
                            i64::from(i32::from_le_bytes(d))
                        } else {
                            i64::from(i32::from_be_bytes(d))
                        }
                    }
                    // The unsigned 4-byte width ZERO-extends, for the same reason `u8`
                    // and `u16` do one and two widths down: sign-extending it reads every
                    // value past 2147483647 back as a negative number.
                    Parts::IntRaw(_, _) => {
                        let d: [u8; 4] = data[0..4].try_into().unwrap();
                        if little_endian {
                            i64::from(u32::from_le_bytes(d))
                        } else {
                            i64::from(u32::from_be_bytes(d))
                        }
                    }
                    _ => unreachable!(),
                };
                self.database.store_mut(&val).set_int(val.rec, val.pos, v);
            } else if matches!(
                &self.database.types[db_tp as usize].parts,
                Parts::Struct(_) | Parts::EnumValue(_, _)
            ) {
                // @PLN85 p9: like the Vector arm, a struct's RECORD DbRef is
                // stored in the slot `val` refs — deref it and fill the record.
                // Writing into `val` directly filled the eval-stack slot, so the
                // record was never populated and the delivered value was the slot
                // bytes reinterpreted as a DbRef.  Native derefs (FileVal for
                // DbRef); this was the interp-only read half.
                let rec_ref = self.database.store(&val).read::<DbRef>(val.rec, val.pos);
                self.database
                    .write_data(&rec_ref, db_tp, little_endian, &data);
            } else {
                self.database.write_data(&val, db_tp, little_endian, &data);
            }
        }
    }

    #[expect(clippy::too_many_lines, reason = "one read, both file backends")]
    pub fn read_file(&mut self) {
        let bytes = self.get_stack::<i64>();
        let val = self.get_stack::<DbRef>();
        let file = self.get_stack::<DbRef>();
        let db_tp = self.code::<u16>();
        if file.rec == 0 {
            return;
        }
        let format = self
            .database
            .store(&file)
            .get_byte(file.rec, file.pos + 32, 0);
        // format: 1=TextFile, 2=LittleEndian, 3=BigEndian, 5=NotExists.
        if format != 1 && format != 5 && format != 2 && format != 3 {
            return;
        }
        let little_endian = format == 2;
        let raw_next = self.database.store(&file).get_long(file.rec, file.pos + 16);
        let next_pos = if raw_next == i64::MIN { 0 } else { raw_next };
        self.database
            .store_mut(&file)
            .set_long(file.rec, file.pos + 8, next_pos);
        // A count below zero (or null) reads nothing; no count is narrowed, so 2^32 + k asks for
        // 2^32 + k bytes and gets what the file holds.
        let n = usize::try_from(bytes).unwrap_or(0);
        // STDLIB_FILES § `f#read(n) as T`: a count below T's storage width answers null and
        // the position does not move — it reads as a short read, which takes no byte
        // (loft#2119).  Text has no width.
        let narrow = !self.database.is_text_type(db_tp) && n < self.database.binary_size(db_tp);
        #[cfg(host_fs)]
        {
            // FS-D: seek JS cursor to position then read n bytes.
            let file_path = {
                let store = self.database.store(&file);
                store
                    .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                    .to_owned()
            };
            crate::wasm::host_fs_seek(&file_path, next_pos);
            let read = if narrow {
                Some(Vec::new())
            } else {
                crate::wasm::host_fs_read_bytes(&file_path, n)
            };
            if let Some(data) = read {
                let actual = data.len();
                // A SHORT binary read answers null and `#next` stays where it was, as the
                // non-host read below does (loft#2119); text takes what arrived.
                if self.database.is_text_type(db_tp) || actual >= n {
                    self.database.store_mut(&file).set_long(
                        file.rec,
                        file.pos + 16,
                        next_pos + actual as i64,
                    );
                }
                self.dispatch_read_data(val, db_tp, little_endian, data, n);
            }
        }
        #[cfg(not(host_fs))]
        {
            let f_nr = self.database.files.len() as i32;
            let mut file_ref = self
                .database
                .store(&file)
                .get_i32_raw(file.rec, file.pos + 28);
            if file_ref == i32::MIN {
                // #255 / @PLN9: resolve against the program anchor — only to OPEN the file; an
                // open handle reads on without asking the file system for the path again.
                let resolved = {
                    let s = self.database.store(&file);
                    let raw = s.get_str(s.get_u32_raw(file.rec, file.pos + 24)).to_owned();
                    self.database.resolve_path(&raw)
                };
                let shown = resolved.clone().unwrap_or_default();
                let store = self.database.store_mut(&file);
                match crate::file_access::open_resolved(resolved.as_deref()) {
                    Ok(mut f) => {
                        // apply stored seek position on first open.
                        if next_pos != 0 {
                            let _ = f.seek(SeekFrom::Start(next_pos as u64));
                        }
                        store.set_i32_raw(file.rec, file.pos + 28, f_nr);
                        self.database.files.push(Some(
                            crate::database::loft_file::LoftFile::reader(f, shown.as_str()),
                        ));
                        file_ref = f_nr;
                    }
                    Err(e) => {
                        // A failed open must NOT leave a dangling ref — indexing
                        // `files[]` with it panicked.  Warn and skip the read (the
                        // recoverable-fault posture), mirroring both the write
                        // path's create fix and the native runtime
                        // (`file_handle_read` → i32::MIN → return).
                        eprintln!("file open error: {e}");
                        return;
                    }
                }
            } else if let Some(Some(f)) = self.database.files.get_mut(file_ref as usize) {
                // Handle already open: user may have set #next explicitly to seek.
                // Sync the OS file handle with the stored next_pos.
                let _ = f.seek(SeekFrom::Start(next_pos as u64));
            }
            let is_text = self.database.is_text_type(db_tp);
            // The buffer grows with the bytes that arrive, never to the count asked for: a count
            // read from the file itself (a length prefix) asks for what it likes, and what the
            // file holds bounds what is kept.
            let mut data = Vec::new();
            let actual = if narrow {
                0
            } else if let Some(Some(f)) = self.database.files.get_mut(file_ref as usize) {
                let got = Read::by_ref(f)
                    .take(n as u64)
                    .read_to_end(&mut data)
                    .unwrap_or_else(|e| {
                        if is_text {
                            eprintln!("file read error: {e}");
                        }
                        0
                    });
                if is_text || got >= n {
                    got.min(data.len())
                } else {
                    0
                }
            } else {
                0
            };
            self.database.store_mut(&file).set_long(
                file.rec,
                file.pos + 16,
                next_pos + actual as i64,
            );
            data.truncate(actual);
            self.dispatch_read_data(val, db_tp, little_endian, data, n);
        }
    }

    pub fn seek_file(&mut self) {
        let pos = self.get_stack::<i64>();
        let file = self.get_stack::<DbRef>();
        if file.rec == 0 {
            return;
        }
        #[cfg(host_fs)]
        {
            // FS-D: seek JS-side cursor and update store #next position.
            let file_path = {
                let store = self.database.store(&file);
                store
                    .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                    .to_owned()
            };
            crate::wasm::host_fs_seek(&file_path, pos);
            self.database
                .store_mut(&file)
                .set_long(file.rec, file.pos + 16, pos);
        }
        #[cfg(not(host_fs))]
        {
            let file_ref = self
                .database
                .store(&file)
                .get_i32_raw(file.rec, file.pos + 28);
            if file_ref == i32::MIN {
                // File not yet open — store the seek position in #next so the first
                // read/write applies it after opening the file.
                self.database
                    .store_mut(&file)
                    .set_long(file.rec, file.pos + 16, pos);
            } else if let Some(f) = &mut self.database.files[file_ref as usize]
                && let Err(e) = f.seek(SeekFrom::Start(pos as u64))
            {
                eprintln!("file seek error: {e}");
            }
        }
    }

    pub fn size_file(&mut self) {
        let file = self.get_stack::<DbRef>();
        if file.rec == 0 {
            self.put_stack(i64::MIN);
            return;
        }
        #[cfg(host_fs)]
        {
            // FS-D: get file size from JS host bridge.
            let file_path = {
                let store = self.database.store(&file);
                store
                    .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                    .to_owned()
            };
            let size = crate::wasm::host_fs_file_size(&file_path);
            self.put_stack(if size < 0 { i64::MIN } else { size });
        }
        #[cfg(not(host_fs))]
        {
            let store = self.database.store(&file);
            let file_path = store
                .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                .to_owned();
            // #255 / @PLN9: re-home against the program anchor.
            let file_path = self.database.resolve_path(&file_path);
            let size = file_path.map_or(i64::MIN, |p| {
                crate::file_access::metadata(crate::file_access::at(&p))
                    .map_or(i64::MIN, |meta| meta.len() as i64)
            });
            self.put_stack(size);
        }
    }

    pub fn sync_file(&mut self) {
        let file = self.get_stack::<DbRef>();
        if file.rec == 0 {
            self.put_stack(false);
            return;
        }
        #[cfg(host_fs)]
        {
            let _ = file;
            self.put_stack(false);
        }
        #[cfg(not(host_fs))]
        {
            let file_ref = self
                .database
                .store(&file)
                .get_i32_raw(file.rec, file.pos + 28);
            let ok = if file_ref != i32::MIN
                && (file_ref as usize) < self.database.files.len()
                && let Some(f) = &self.database.files[file_ref as usize]
            {
                f.sync_data().is_ok()
            } else {
                true
            };
            self.put_stack(ok);
        }
    }

    pub fn truncate_file(&mut self) {
        let size = self.get_stack::<i64>();
        let file = self.get_stack::<DbRef>();
        if file.rec == 0 {
            self.put_stack(false);
            return;
        }
        #[cfg(host_fs)]
        {
            // FS-D: truncate by reading current content, slicing, and rewriting.
            let file_path = {
                let store = self.database.store(&file);
                store
                    .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                    .to_owned()
            };
            let ok = if let Some(mut bytes) = crate::wasm::host_fs_read_binary(&file_path) {
                let new_len = size.max(0) as usize;
                bytes.truncate(new_len);
                bytes.resize(new_len, 0);
                crate::wasm::host_fs_write_binary(&file_path, &bytes) == 0
            } else {
                false
            };
            self.put_stack(ok);
        }
        #[cfg(not(host_fs))]
        {
            let path = {
                let store = self.database.store(&file);
                store
                    .get_str(store.get_u32_raw(file.rec, file.pos + 24))
                    .to_owned()
            };
            // #255 / @PLN9: re-home against the program anchor.
            let path = self.database.resolve_path(&path);
            // Close any open handle: the handle may be in read or write mode with a stale
            // position, and after resize the position might be beyond the new end of file.
            let file_ref = self
                .database
                .store(&file)
                .get_i32_raw(file.rec, file.pos + 28);
            if file_ref != i32::MIN && (file_ref as usize) < self.database.files.len() {
                self.database.files[file_ref as usize] = None;
                self.database
                    .store_mut(&file)
                    .set_i32_raw(file.rec, file.pos + 28, i32::MIN);
                self.database
                    .store_mut(&file)
                    .set_long(file.rec, file.pos + 8, i64::MIN);
                self.database
                    .store_mut(&file)
                    .set_long(file.rec, file.pos + 16, i64::MIN);
            }
            let ok = path
                .as_deref()
                .ok_or_else(crate::file_access::path_refused)
                .and_then(|p| {
                    crate::file_access::open_with(
                        crate::file_access::at(p),
                        OpenOptions::new().write(true),
                    )
                })
                .and_then(|f| f.set_len(size as u64))
                .is_ok();
            self.put_stack(ok);
        }
    }

    pub fn free_ref(&mut self) {
        let db = self.get_stack::<DbRef>();
        self.free_ref_db(db);
    }

    /// Plan-57 store-identity gate (`OpFreeRefTag`): pop the DbRef, read the
    /// allocation-site `tag` operand, verify it against the store's recorded tag
    /// (a mismatch means a wrong-store / cross-owner free that `free_named` would
    /// otherwise silently no-op), then free.  Verification build only.
    ///
    /// # Panics
    /// Panics (release included) on a store-tag mismatch — a wrong-store /
    /// cross-owner free.  Only reachable when the `LOFT_STORE_TAG` gate emitted
    /// this op (a deliberate testing build); the op is absent otherwise.
    pub fn free_ref_tag(&mut self) {
        let db = self.get_stack::<DbRef>();
        let tag = u32::from(self.code::<u16>());
        if db.store_nr != u16::MAX && (db.store_nr as usize) < self.database.allocations.len() {
            let st = &self.database.allocations[db.store_nr as usize];
            // Hard assert (not debug_assert): this op only exists when the
            // LOFT_STORE_TAG gate emitted it — a deliberate testing build — so it
            // must fire in release too. Zero cost when the gate is off (op absent).
            // `tag == 0` covers a slot reused by a NON-`OpDatabase` allocator (e.g.
            // `file()`) after a tagged store freed it — `free_named` resets the tag
            // to 0, so the stale tag never false-positives.  What remains a hard
            // error: a free of a REUSED store re-tagged by a different `OpDatabase`
            // owner (the wrong-store / cross-owner free this gate exists to catch).
            assert!(
                !st.live || st.tag == 0 || st.tag == tag,
                "store-tag mismatch on free: store #{} has tag {} but OpFreeRefTag expected {}",
                db.store_nr,
                st.tag,
                tag,
            );
        }
        self.free_ref_db(db);
    }

    /// Plan-57 store-identity gate (`OpStoreTag`): pop the DbRef, read the
    /// allocation-site `tag` operand, stamp it on the store so a later
    /// `OpFreeRefTag` can verify the free corresponds.  Verification build only.
    pub fn store_tag(&mut self) {
        let db = self.get_stack::<DbRef>();
        let tag = u32::from(self.code::<u16>());
        if db.store_nr != u16::MAX && (db.store_nr as usize) < self.database.allocations.len() {
            self.database.allocations[db.store_nr as usize].tag = tag;
        }
    }

    /// The body of [`free_ref`], factored so [`free_ref_tag`] reuses it after the
    /// DbRef is already popped (the tag operand sits between the popped ref and the
    /// free in the tagged op).
    pub fn free_ref_db(&mut self, db: DbRef) {
        // S37: coroutine DbRefs use store_nr == COROUTINE_STORE (u16::MAX).
        // database.free() is a no-op for this sentinel.  Free the coroutine frame
        // explicitly so that text_owned, stack_bytes, and call_frames are released
        // when a `for` loop exits early (before the generator exhausts).
        if db.store_nr == super::COROUTINE_STORE {
            self.release_cursor_count(&db);
            self.release_cursor_stash(&db);
            self.free_coroutine(&db);
            return;
        }
        // @PLN199 D1 — a compiled library's generator lives in the host's native table.
        if db.store_nr == crate::database::NATIVE_COROUTINE_STORE {
            self.release_cursor_count(&db);
            self.release_cursor_stash(&db);
            self.release_native_text_yield(db);
            crate::coroutine_host::free_native_coroutine(db, &mut self.database);
            return;
        }
        // A `File` the store holds releases its handle inside the free (`@FR-H-Handle`).
        self.database.free(&db);
    }

    pub fn format_database(&mut self) {
        let pos = self.code::<u16>();
        let s = self.format_db();
        // `format_db` pops the composite value's 12-byte DbRef, advancing TOS by
        // `stack_step(12)` (16 under `LOFT_ALIGN`, 12 unaligned).  Back up the
        // destination-buffer offset by the same stepped width so the `String` slot is
        // read on its boundary (`size_ref == 12` is the lone non-8-multiple term here).
        let off = pos - self.stack_step(size_ref()) as u16;
        self.string_mut(off).push_str(&s);
    }

    pub fn format_stack_database(&mut self) {
        let pos = self.code::<u16>();
        let s = self.format_db();
        // See `format_database` — back up by the stepped DbRef width so the destination
        // `String` slot is read on its 8-byte boundary.
        let off = pos - self.stack_step(size_ref()) as u16;
        self.string_ref_mut(off).push_str(&s);
    }

    pub fn sizeof_ref(&mut self) {
        let db = self.get_stack::<DbRef>();
        let new_value: i64 = if db.rec == 0 {
            0
        } else {
            let db_tp = self.database.store(&db).get_int(db.rec, 4) as u16;
            i64::from(self.database.size(db_tp))
        };
        self.put_stack(new_value);
    }

    pub(super) fn format_db(&mut self) -> String {
        let db_tp = self.code::<u16>();
        let format = self.code::<u8>();
        let val = self.get_stack::<DbRef>();
        // validate DbRef and known_type before raw pointer access
        #[cfg(debug_assertions)]
        {
            assert!(
                val.store_nr == u16::MAX
                    || (val.store_nr as usize) < self.database.allocations.len(),
                "format_db: store_nr={} out of range (allocations.len={}), \
                 rec={}, pos={}, db_tp={}",
                val.store_nr,
                self.database.allocations.len(),
                val.rec,
                val.pos,
                db_tp
            );
            assert!(
                (db_tp as usize) < self.database.types.len(),
                "format_db: db_tp={} out of range (types.len={}), \
                 store_nr={}, rec={}, pos={}",
                db_tp,
                self.database.types.len(),
                val.store_nr,
                val.rec,
                val.pos
            );
        }
        // `@C177`, `(F-Mode)` — a DISPLAY render (no `:j`) writes a type's own
        // `operator to_text` at every depth; DATA never does.
        let table = if format & 2 == 0 {
            self.display_overrides().to_vec()
        } else {
            Vec::new()
        };
        let display = !table.is_empty();
        if display {
            self.database.begin_display(table);
        }
        let mut s = String::new();
        let top = ShowDb {
            stores: &self.database,
            store: val.store_nr,
            rec: val.rec,
            pos: val.pos,
            known_type: db_tp,
            pretty: format & 1 > 0,
            json: format & 2 > 0,
            loft: false,
            dump: false,
            compact: false,
            max_depth: u16::MAX,
            max_elements: u16::MAX,
        };
        // `@FR-F-Render-Ref` — references render as pointers, `$refs` beside them.
        self.database.render_top(&mut s, &top);
        if display {
            let met = self.database.end_display();
            if !met.is_empty() {
                let texts: Vec<String> = met
                    .iter()
                    .map(|&(db, o)| self.call_display_override(o, db))
                    .collect();
                s = crate::database::fill_display_marks(&s, &texts);
            }
        }
        s
    }

    /// `@C177` — the program's types with their own `operator to_text`, read once.
    fn display_overrides(&mut self) -> &[(u16, u32)] {
        if self.render_table.is_none() {
            let table = self
                .data_ptr
                .get()
                .map(crate::data::Data::render_overrides)
                .unwrap_or_default();
            self.render_table = Some(table);
        }
        self.render_table.as_deref().unwrap_or(&[])
    }

    /// `@C177` — the text the override `o` gives the record at `db`; a nested value receives
    /// the empty spec, since the hole's spec shapes the rendering as a whole.
    fn call_display_override(&mut self, o: u32, db: DbRef) -> String {
        let mut this = crate::host_abi::LibArg::ZERO;
        this.dbref = db;
        // A plain enum is a byte, not a record: its override takes the value the walk met.
        if self.data_ptr.get().is_some_and(|d| {
            matches!(
                d.def(o).attributes().first().map(|a| a.typedef.base()),
                Some(crate::data::Type::Enum(_, false, _))
            )
        }) {
            this.scalar = i64::from(self.database.store(&db).get_byte(db.rec, db.pos, 0) as u8);
        }
        let mut spec = crate::host_abi::LibArg::ZERO;
        spec.text_ptr = "".as_ptr();
        spec.text_len = 0;
        let visible = self.data_ptr.get().map_or(1, |d| {
            d.def(o).attributes().iter().filter(|a| !a.hidden).count()
        });
        let args: Vec<crate::host_abi::LibArg> = if visible > 1 {
            vec![this, spec]
        } else {
            vec![this]
        };
        let none = DbRef {
            store_nr: 0,
            rec: 0,
            pos: 0,
        };
        let ret = self.call_back(o, none, &args);
        if ret.text_ptr.is_null() {
            return "null".to_string();
        }
        // SAFETY: `call_back` answers a text as the bytes of `call_back_text`, valid until the
        // next call back.
        let bytes = unsafe { std::slice::from_raw_parts(ret.text_ptr, ret.text_len) };
        String::from_utf8_lossy(bytes).into_owned()
    }

    pub fn database(&mut self) {
        let var = self.code::<u16>();
        let db_tp = self.code::<u16>();
        let code_pos = self.code_pos;
        self.alloc_record_at(var, db_tp, code_pos);
    }

    /// `OpDatabaseNP` (`@FR-R-CompleteWrite`): [`State::database`] without the default
    /// prefill — the literal group that follows writes every field.
    pub fn database_n_p(&mut self) {
        let var = self.code::<u16>();
        let db_tp = self.code::<u16>();
        let code_pos = self.code_pos;
        self.alloc_record_prefill(var, db_tp, code_pos, false);
    }

    /// Allocate a fresh `db_tp` record into variable slot `var`, reusing the slot's
    /// current store in place (`clear` + `claim`) or a fresh store when the slot is
    /// null/sentinel. The core of `OpDatabase`; also used by `bind_or_copy` (@PLN85).
    fn alloc_record_at(&mut self, var: u16, db_tp: u16, code_pos: u32) {
        self.alloc_record_prefill(var, db_tp, code_pos, true);
    }

    /// [`State::alloc_record_at`], the default prefill only when `prefill`.
    fn alloc_record_prefill(&mut self, var: u16, db_tp: u16, code_pos: u32, prefill: bool) {
        // B2-runtime: for EnumValue types, the record must be large enough
        // for the parent enum's largest variant.  The parent's size covers
        // all variants; the variant's own size may be smaller (unit variants).
        let size = self.database.enum_parent_size(db_tp);
        let mut db = self.get_var::<DbRef>(var);
        // `@FR-R-HostStore` — a buffer naming its caller's store: the record is claimed there.
        if crate::keys::is_store_buf(&db) {
            let r = self.database.claim_in_store_buf(&db, db_tp);
            *self.mut_var::<DbRef>(var) = r;
            return;
        }
        if crate::keys::trace_db() {
            // `pc` is the allocating op's position (the `@abs` column of `loft introspect`) and
            // `name` the record's type: with the free line's `pc`, a store that is never freed
            // names the site that made it and what it holds.
            eprintln!(
                "[db] OpDatabase var={var} db_tp={db_tp} name={} pc={code_pos} db=#{}@{},{} \
                 size={size}",
                self.database.type_name(db_tp),
                db.store_nr,
                db.rec,
                db.pos,
            );
        }
        // Handle u16::MAX sentinel inputs,
        // so the bytecode VM's `database` opcode accepts the
        // sentinel a caller-side `OpInitRefSentinel` reset
        // produces.  Without this, `clear()` below would OOB into
        // `allocations[u16::MAX as usize]`.
        let mut fresh = db.store_nr == u16::MAX;
        if !fresh && self.database.mint_at_place(&db, db_tp) {
            return;
        }
        // `@FR-G-Arg-Rebind` — a store a live generator frame names keeps the value the frame
        // was handed: the rebind mints into a fresh store.
        if !fresh && self.database.detach_if_frame_held(&db) {
            fresh = true;
        }
        if fresh {
            db = self.database.null();
            *self.mut_var::<DbRef>(var) = db;
        }
        // `@FR-H-KeepRoom` — a store whose root is the `main_vector<T>` wrapper minted again:
        // the room its vector reached, read before the mint drops it.
        let room = if fresh {
            None
        } else {
            self.database.wrapper_room(&db, db_tp)
        };
        let r = self.alloc_record_into(&db, db_tp, size, code_pos, fresh, prefill);
        if let Some((field, reached, elem_size)) = room {
            let v = DbRef {
                store_nr: r.store_nr,
                rec: r.rec,
                pos: field,
            };
            crate::vector::pre_alloc_vector(&v, reached, elem_size, &mut self.database.allocations);
            // The mint is the buffer's clear (the prologue clause drops the clear itself), so
            // `LOFT_TRACE_CLEAR` reports it as the clear's reset: the position it read and the
            // capacity it kept.
            if crate::env_once!(std::env::var("LOFT_TRACE_CLEAR").is_ok()) {
                eprintln!(
                    "[clear] store={} rec=1 pos={field} kt={db_tp} (a mint keeping the room)",
                    r.store_nr
                );
                eprintln!(
                    "[clear] reset store={} size={elem_size} cap={}",
                    r.store_nr,
                    crate::vector::reached_capacity(&v, elem_size, &self.database.allocations)
                );
            }
        }
        if crate::keys::trace_db() {
            eprintln!("[db]   -> var={var} now #{}", r.store_nr);
        }
        let db = self.mut_var::<DbRef>(var);
        db.store_nr = r.store_nr;
        db.rec = 1;
        db.pos = 8;
    }

    /// Claim a fresh `db_tp` record of `size` payload bytes in `db`'s store and
    /// stamp its header — the store-side half of [`alloc_record_at`], split out
    /// so a caller that has no variable slot to write back to (the entry frame's
    /// hidden return buffer, #618) allocates by exactly the same rules.
    /// The returned `DbRef` addresses the record's payload.  `fresh` says `db` is a store
    /// [`Stores::null`] has just initialised, which needs no second `clear`; `prefill` writes
    /// the type's defaults (`OpDatabaseNP` leaves them to the literal that follows).
    fn alloc_record_into(
        &mut self,
        db: &DbRef,
        db_tp: u16,
        size: u16,
        code_pos: u32,
        fresh: bool,
        prefill: bool,
    ) -> DbRef {
        let kept = if fresh {
            Vec::new()
        } else {
            self.database.clear(db)
        };
        // The record layout is: word 0 = size header (4 B) + type tag (4 B),
        // payload from byte 8.  `Stores::claim` takes WORDS, so the payload's
        // `size` BYTES need `1 + ceil(size / 8)` words — passing `size` raw
        // under-claims for 1-byte payloads (a single-boolean struct/closure
        // record got zero payload bytes and wrote into the next word).
        let r = self.database.claim(db, 1 + u32::from(size).div_ceil(8));
        // `@FR-H-Removed` — the records a stored reference named went with the old content.
        self.database.allocations[r.store_nr as usize].entomb_kept(&kept);
        self.database.allocations[r.store_nr as usize].set_created_at(code_pos);
        // P259 commit 3 — record the type allocated into this store so
        // free_named can recognise closure-record stores at free time
        // (cascade-free walks `__closure_*` records' DbRef fields).
        self.database.allocations[r.store_nr as usize].set_known_type(db_tp);
        // The record this op mints is READ before it is fully written — `clear_vector`
        // asks a collection handle "is there a vector here?" and a fresh store's answer
        // must be "no".  `set_default_value` writes the TYPED defaults at the registered
        // field positions; this clears the record's remaining bytes, which is where the
        // store-root wrapper's handle is read from.  One small fill per store CREATION,
        // against a memset on every claim (the `LOFT_POISON_CLAIM` census: this shape is
        // the interpreter's whole dependence on zero-on-claim).
        //
        // BEFORE the type tag, never after: `zero_fill` starts at byte 4, which IS the
        // tag — and `State::sizeof_ref` reads the tag with an 8-byte `get_int(rec, 4)`,
        // so erasing it made every `sizeof` answer type 0 (tests/scripts/89-sizeof).
        self.database.store_mut(&r).zero_fill(r.rec);
        self.database
            .store_mut(&r)
            .set_u32_raw(r.rec, 4, u32::from(db_tp));
        if prefill {
            self.database.set_default_value(db_tp, &r);
        }
        DbRef {
            store_nr: r.store_nr,
            rec: 1,
            pos: 8,
        }
    }

    /// Allocate the hidden heap return buffer an entry function's caller is
    /// contracted to supply, for a `ref_return`-promoted attr of type `t`
    /// (#618).  `None` when the type has no shared-store schema name — the
    /// caller then falls back to the null sentinel, i.e. today's behaviour.
    ///
    /// An ordinary call site emits `OpDatabase` on a local before the call
    /// (`__ref_1 = null; OpDatabase(__ref_1, main_vector<integer>); get(__ref_1)`);
    /// `execute_argv` has no bytecode to do that, so it allocates here instead.
    pub(crate) fn alloc_hidden_return_buffer(
        &mut self,
        data: &crate::data::Data,
        t: &crate::data::Type,
    ) -> Option<DbRef> {
        let tname = crate::opt::native_key::hidden_dest_type_name(data, &self.database, t)?;
        let db_tp = self.database.name(&tname);
        if db_tp == u16::MAX {
            return None;
        }
        // B2-runtime: EnumValue records must fit the parent enum's largest variant.
        let size = self.database.enum_parent_size(db_tp);
        let fresh = self.database.null();
        Some(self.alloc_record_into(&fresh, db_tp, size, self.code_pos, true, true))
    }

    /// `OpNewRecordNP` (`@FR-R-CompleteWrite`): [`State::new_record`] without the default
    /// prefill — the literal group that follows writes every field of the element.
    pub fn new_record_n_p(&mut self) {
        let parent_tp = self.code::<u16>();
        let fld = self.code::<u16>();
        let data = self.get_stack::<DbRef>();
        let new_value = self.database.record_new_np(&data, parent_tp, fld);
        self.put_stack(new_value);
    }

    pub fn new_record(&mut self) {
        let parent_tp = self.code::<u16>();
        let fld = self.code::<u16>();
        let data = self.get_stack::<DbRef>();
        let new_value = self.database.record_new(&data, parent_tp, fld);
        self.database.set_default_value(
            if fld == u16::MAX {
                self.database.content(parent_tp)
            } else {
                self.database
                    .content(self.database.field_type(parent_tp, fld))
            },
            &new_value,
        );
        self.put_stack(new_value);
    }

    /// `OpGetRecord` — the keyed lookup `c[k]`.  Its one exit answers the record as a VALUE:
    /// `nullref` for a miss, whichever arm below missed (`DbRef::or_null`, @FR-L-Null).
    pub fn get_record(&mut self) {
        let (db_tp, key) = self.read_key(false);
        let data = self.get_stack::<DbRef>();
        let res = if data.rec == 0 {
            DbRef::NULL
        } else {
            // On a miss, consult a bound source; identical to `find` for an unbound
            // collection.  Split here rather than inside `Stores` so the `&mut Stores`
            // borrow ends between the miss and the fetch, allowing a loft-defined driver
            // function to run on `self`.
            let found = self.database.find(&data, db_tp, &key);
            if found.rec != 0 || !self.database.lazy_bound(&data) {
                // Resident: no query, no source, ordinary loft speed.  Or a miss on a
                // collection nothing is bound to, which is final — asked BEFORE the
                // driver question below, whose answer walks the program's definitions.
                found
            } else if let Some(source) = self
                .database
                .lazy_loft_source(&data, self.has_lazy_driver(db_tp))
            {
                // A backend core has no Rust driver for: run the loft driver, then re-run
                // `find` so the collection stays the only authority on what is resident,
                // never handing back what the fetch returned directly.
                self.lazy_fetch_through_loft(&data, db_tp, &key, &source);
                self.database.find(&data, db_tp, &key)
            } else {
                self.database.fetch_missing(&data, db_tp, &key)
            }
        };
        self.put_stack(res.or_null());
    }

    /// Does this program declare a lazy driver for what this collection holds?
    ///
    /// The question that decides whether a source core CAN drive is nonetheless
    /// served by loft. Answered here rather than in `Stores`, because only
    /// `State` reaches `Data`; `--native` answers the same question off the table
    /// generated `init()` filled, and the two must agree or one backend quietly
    /// takes a different path through the same program.
    ///
    /// A malformed driver set answers `true`: the refusal then travels down the
    /// loft path and is REPORTED, where answering `false` would silently fall
    /// back to Rust and swallow the mistake.
    fn has_lazy_driver(&self, db_tp: u16) -> bool {
        let handle = &self.data_ptr;
        let Some(data) = handle.get() else {
            return false;
        };
        let element = self.database.element_type_name(db_tp);
        match data.lazy_fetch_driver_for(element) {
            Ok(found) => found.is_some(),
            Err(_) => true,
        }
    }

    /// Run the program's own lazy driver for one missing key.
    ///
    /// The driver is a loft function, and everything about this is deliberately
    /// the ordinary call it looks like: it receives the COLLECTION, so what it
    /// inserts lands in the very collection the lookup is walking, and the caller
    /// then re-runs the lookup.
    ///
    /// ```loft
    /// fn lazy_fetch(coll: hash<Person[id]>, source: text,
    ///               key_int: integer, key_text: text) -> integer
    /// ```
    ///
    /// **The driver is chosen by the collection's ELEMENT TYPE.** A program may
    /// declare one per type (`lazy_fetch`, `lazy_fetch_orders`, …), and what each
    /// serves is read off its collection parameter rather than its name, keeping
    /// each driver's insertions matched to its own collection's element type.
    ///
    /// Answer `1` when the record was inserted, `0` when the source was reached
    /// and does not hold that key. **The two are not the same fact and must not
    /// read the same**: "no such person" is stable and true, "the source is down"
    /// is neither — so a driver that cannot reach its source reports the reason
    /// through `store_lazy_fail` and the lookup answers null.
    ///
    /// A FAULT inside the driver is contained rather than propagated
    /// ([`State::run_until_return`]): a buggy driver must not turn a lookup into
    /// a program halt, matching the fault containment of Rust-driven sources.
    fn lazy_fetch_through_loft(
        &mut self,
        coll: &DbRef,
        db_tp: u16,
        key: &[crate::keys::Content],
        source: &str,
    ) {
        let handle = &self.data_ptr;
        let Some(data) = handle.get() else {
            self.database.lazy_fail(
                coll,
                "a lazy fetch needs a running program to call its driver",
            );
            return;
        };
        let element = self.database.element_type_name(db_tp).to_string();
        let d_nr = match data.lazy_fetch_driver_for(&element) {
            Ok(Some(d)) => d,
            Ok(None) => {
                // Failure path 1, and it is the whole reason `Loft` is its own
                // source kind: an unserved backend reads as UNREACHABLE and names
                // itself rather than misclassifying as a `.store` image.
                //
                // Names the ELEMENT TYPE, because each driver serves its declared
                // collection element type; a collection with no matching driver
                // reports which driver signature to write.
                self.database.lazy_fail(
                    coll,
                    &crate::database::lazy::no_lazy_driver(source, &element),
                );
                return;
            }
            Err(why) => {
                self.database.lazy_fail(coll, &why);
                return;
            }
        };
        // One key, whichever spelling it arrived in — the same limit the paged
        // loader has, and for the same reason: a composite key needs associated
        // types to carry it, and fetching the WRONG row is worse than answering
        // absent.
        let (key_int, key_text) = match key {
            [crate::keys::Content::Long(k)] => (*k, String::new()),
            [crate::keys::Content::Str(s)] => (0, s.str().to_string()),
            _ => {
                self.database.lazy_fail(
                    coll,
                    "a composite key cannot be fetched — a driver is given one key",
                );
                return;
            }
        };
        let args = [
            crate::state::LoftArg::Ref(*coll),
            crate::state::LoftArg::Text(source),
            crate::state::LoftArg::Int(key_int),
            crate::state::LoftArg::Text(&key_text),
        ];
        // The teardown the fault cannot run. Every store the driver creates is
        // remembered for the length of the call; on a fault they are what its
        // abandoned frames held, and freeing them is what stops a traversal over
        // an unreachable source leaking once per failed fetch.
        let outer_watch = self.database.lazy_watch_begin();
        let answer = self.run_until_return(d_nr, &args);
        self.database.lazy_watch_end(outer_watch, answer.is_err());
        match answer {
            // Inserted, or a genuine absence. Neither clears an earlier failure:
            // a success says nothing about what a partial traversal already
            // lost, and reporting "healthy" afterwards would hide that loss.
            Ok(1 | 0) => {}
            // A driver that answered something else did not follow the contract,
            // and guessing which of the two it meant is how an unreachable
            // source starts reading as an empty table.
            Ok(other) => self.database.lazy_fail(
                coll,
                &format!(
                    "`lazy_fetch` answered {other}; it must answer 1 (inserted) or 0 (absent)"
                ),
            ),
            Err(why) => self.database.lazy_fail(coll, &why),
        }
    }

    /**
    Iterate through a data structure from a given key to a given end-key.
    # Panics
    When called on a not implemented data-structure
    */
    pub fn iterate(&mut self) {
        let on = self.code::<u8>();
        let arg = self.code::<u16>();
        let keys_size = self.code::<u8>();
        let mut keys = Vec::new();
        for _ in 0..keys_size {
            keys.push(Key {
                type_nr: self.code::<i8>(),
                position: self.code::<u16>(),
                start: self.code::<i32>(),
            });
        }
        let from_key = self.code::<u8>();
        let till_key = self.code::<u8>();
        let till = self.stack_key(till_key, &keys);
        let from = self.stack_key(from_key, &keys);
        let data = self.get_stack::<DbRef>();
        // A holder with no record — a field reached through `nullref` — holds no
        // collection, and the cursor says so before any store is resolved: `finish ==
        // u32::MAX` is what `step` reads as "done".  Resolving the store first indexed
        // `allocations[u16::MAX]`.
        if data.rec == 0 {
            self.put_stack((u64::from(u32::MAX) << 32) | u64::from(u32::MAX));
            return;
        }
        // Start the loop at the 'till' key and walk to the 'from' key
        let reverse = on & 64 != 0;
        // The 'till' key is exclusive the found key
        let ex = on & 128 == 0;
        let start;
        let finish;
        let all = &self.database.allocations;
        let trace_iter = std::env::var("LOFT_ITERATE_TRACE").is_ok();
        match on & 63 {
            1 => {
                // index points to the record position inside the store.  The cursor
                // derivation is shared with the native runtime (loft#691) — the two
                // had their own copies and drifted apart.
                let (s_cur, f_cur) =
                    btree::range_cursors(&data, all, &keys, &from, &till, ex, reverse);
                start = s_cur;
                finish = f_cur;
                if trace_iter {
                    eprintln!(
                        "[iterate] on=index reverse={reverse} ex={ex} start={start} finish={finish} from_keys={} till_keys={}",
                        from.len(),
                        till.len()
                    );
                }
            }
            2 => {
                // sorted points to the position of the record inside the vector
                // empty from/till arrays signal "no constraint on this side".
                // Phase 2c: sorted collection pointer is a 4-byte u32 — using
                // `get_int` (8 bytes post-2c) overflows into the next field.
                // get_i32_raw returns i32::MIN for unresolved-type fields;
                // guard against negative values (0 = empty, i32::MIN = unresolved).
                let sorted_rec_raw = all[data.store_nr as usize].get_i32_raw(data.rec, data.pos);
                let sorted_rec = if sorted_rec_raw <= 0 {
                    0
                } else {
                    sorted_rec_raw as u32
                };
                let vec_len = if sorted_rec == 0 {
                    0
                } else {
                    all[data.store_nr as usize].get_u32_raw(sorted_rec, 4)
                };
                if reverse {
                    // loft#691 — `start` is the cursor `vector_step_rev` pre-decrements
                    // from, so it is one PAST the first element to visit (`>= vec_len` is
                    // its not-started sentinel), and `finish` is the LOWEST position to
                    // visit.  Both were off: the `+ !ex` made an inclusive upper bound
                    // begin one element too high, and searching `from` with `ex` asked
                    // the wrong question — the lower bound is always INCLUSIVE (`ex`
                    // describes the upper one), which is why the forward branch below
                    // hardcodes `true` for it.  The stepper then never compared against
                    // `finish` at all, so a reverse range ran to the first element.
                    start = if till.is_empty() {
                        // no upper bound → start past the last element
                        vec_len
                    } else {
                        vector::sorted_find(&data, ex, arg, all, &keys, &till).0
                    };
                    finish = if from.is_empty() {
                        // no lower bound → finish at 0 (visit all elements down to first)
                        0
                    } else {
                        vector::sorted_find(&data, true, arg, all, &keys, &from).0
                    };
                } else {
                    let s = if from.is_empty() {
                        0
                    } else {
                        vector::sorted_find(&data, true, arg, all, &keys, &from).0
                    };
                    start = if s == 0 { u32::MAX } else { s - 1 };
                    finish = if till.is_empty() {
                        vec_len
                    } else {
                        // @FR-Slice-KeyedIter — the search answers the exclusive end itself:
                        // the first element at (`ex`) or past (`..=`) the bound, whether or not
                        // a stored key equals it.
                        vector::sorted_find(&data, ex, arg, all, &keys, &till).0
                    };
                }
                if trace_iter {
                    eprintln!(
                        "[iterate] on=sorted reverse={reverse} ex={ex} sorted_rec={sorted_rec} \
                         vec_len={vec_len} start={start} finish={finish}"
                    );
                }
            }
            3 | 4 => {
                // ordered points to the position inside the vector of references.
                // on=4 (fresh-scratch hash/radix, source store in the header) shares the
                // exact same cursor setup — only step()'s yield store differs, and its
                // from/till are always empty, so it takes the unbounded answer.
                //
                // The derivation is shared with the native runtime (loft#904), the way
                // `btree::range_cursors` is for an index: each backend had its own copy of
                // the bounded arms, in SLOT INDICES where the stepper walks BYTE OFFSETS,
                // and the two had already drifted apart — invisibly, because neither was
                // ever consumed.
                let (s_cur, f_cur) =
                    vector::ordered_range_cursors(&data, all, &keys, &from, &till, ex, reverse);
                start = s_cur;
                finish = f_cur;
                if trace_iter {
                    eprintln!(
                        "[iterate] on=ordered reverse={reverse} ex={ex} start={start} \
                         finish={finish} from_keys={} till_keys={}",
                        from.len(),
                        till.len()
                    );
                }
            }
            _ => panic!("Not implemented on {on}"),
        }
        // Push the iterator state as ONE contiguous 8-byte value (`cur << 32 | finish`
        // in `{id}#iter_state`), not two separate `u32`s.  Under `LOFT_ALIGN` each
        // `put_stack::<u32>` advances an 8-byte slot, which would leave a 4-byte gap
        // between `start` and `finish` when read back as a single `i64`.  A single `u64`
        // push writes all 8 bytes contiguously in both modes (little-endian: low=`start`,
        // high=`finish`).
        self.put_stack((u64::from(finish) << 32) | u64::from(start));
    }

    pub(super) fn stack_key(&mut self, size: u8, keys: &[Key]) -> Vec<Content> {
        let mut key = Vec::new();
        self.stack_key_into(size, keys, &mut key);
        key
    }

    /// [`Self::stack_key`] into `key`, which is cleared first and keeps its room.
    pub(super) fn stack_key_into(&mut self, size: u8, keys: &[Key], key: &mut Vec<Content>) {
        key.clear();
        for (k_nr, k) in keys.iter().enumerate() {
            if k_nr >= size as usize {
                break;
            }
            match k.type_nr.abs() {
                1 => key.push(Content::Long(self.get_stack::<i64>())),
                2 => key.push(Content::Long(self.get_stack::<i64>())),
                3 => key.push(Content::Single(self.get_stack::<f32>())),
                4 => key.push(Content::Float(self.get_stack::<f64>())),
                5 => key.push(Content::Long(i64::from(self.get_stack::<bool>()))),
                6 => key.push(Content::Str(self.string())),
                7 => key.push(Content::Long(i64::from(self.get_stack::<u8>()))),
                // The five narrow STORAGE widths (`Parts::Int` / `Short` / `Byte` /
                // `ShortRaw` / `IntRaw`).  Narrowing happens at the field boundary, so the bound a
                // caller pushes for a ranged scan is an ordinary 8-byte integer whatever
                // the field's width: every integer width answers a `Content::Long(i64)`
                // and the WIDTH lives in the stored record.
                //
                // Without these arms the interpreter panicked "Unknown key type" on any
                // iteration of a collection keyed on `u8` / `i16` / `i32` / a limited
                // integer — including a bare `for r in coll`, which pushes bounds too, so
                // the collection could be built and counted but never walked (loft#812).
                8..=12 => key.push(Content::Long(self.get_stack::<i64>())),
                _ => panic!("Unknown key type"),
            }
        }
    }

    /**
    Step to the next value for the iterator.
    # Panics
    When requested on a not-implemented iterator.
    */
    pub fn step(&mut self) {
        let state_var = self.code::<u16>();
        let on = self.code::<u8>();
        let arg = self.code::<u16>();
        self.step_walk(state_var, on, arg);
    }

    /// One step of a walk whose state is at frame offset `state_var` and whose collection is
    /// on top of the stack: the state advanced, the collection replaced by the element.
    fn step_walk(&mut self, state_var: u16, on: u8, arg: u16) {
        let cur = self.get_var::<u32>(state_var);
        let finish = self.get_var::<u32>(state_var - 4);
        let reverse = on & 64 != 0;
        let data = self.get_stack::<DbRef>();
        // The holder's record is tested BEFORE its store is resolved: a holder reached
        // through `nullref` has no store to resolve.
        let cur = if data.rec == 0 || finish == u32::MAX {
            new_ref(&data, 0, 0)
        } else {
            match on & 63 {
                1 => {
                    // `arg` is the index type; the cursor is the record last yielded.
                    let all = &self.database.allocations;
                    let n = if cur == 0 {
                        if reverse {
                            btree::last_record(&self.database.bt_hints, &data, all)
                        } else {
                            btree::first_record(&self.database.bt_hints, &data, all)
                        }
                    } else {
                        let keys = self.database.keys(arg);
                        if reverse {
                            btree::previous_record(&self.database.bt_hints, &data, all, keys, cur)
                        } else {
                            btree::next_record(&self.database.bt_hints, &data, all, keys, cur)
                        }
                    };
                    self.put_var(state_var - 8, n);
                    if std::env::var("LOFT_ITERATE_TRACE").is_ok() {
                        eprintln!(
                            "[step] on=index reverse={reverse} cur={cur} -> n={n} finish={finish} done={}",
                            n == finish
                        );
                    }
                    if n == finish {
                        self.put_var(state_var - 12, u32::MAX);
                    }
                    new_ref(&data, n, 8)
                }
                2 => {
                    let mut pos = if cur == u32::MAX {
                        i32::MAX
                    } else {
                        cur as i32
                    };
                    if reverse {
                        // `iterate()` sets start > length for the "not started" sentinel
                        // (pos >= length is treated as past-the-end in vector_step_rev).
                        vector::vector_step_rev(&data, &mut pos, &self.database.allocations);
                        self.put_var(state_var - 8, pos as u32);
                        // loft#691 — stop once the cursor drops below the lowest in-range
                        // position, the mirror of the forward `pos >= finish` below.
                        // Without it a reverse range ignored its lower bound entirely and
                        // ran on to the first element.  `finish == 0` (no lower bound)
                        // never trips, so the open forms walk to the end as before.
                        if pos != i32::MAX && (pos as u32) < finish {
                            pos = i32::MAX;
                        }
                        if pos == i32::MAX {
                            self.put_var(state_var - 12, u32::MAX);
                        }
                    } else {
                        vector::vector_step(&data, &mut pos, &self.database.allocations);
                        self.put_var(state_var - 8, pos as u32);
                        if pos as u32 >= finish {
                            pos = i32::MAX;
                            self.put_var(state_var - 12, u32::MAX);
                        }
                    }
                    self.database.element_reference(
                        &data,
                        if pos == i32::MAX {
                            i32::MAX
                        } else {
                            8 + pos * i32::from(arg)
                        },
                    )
                }
                3 | 4 => {
                    // on=4 (fresh-scratch hash/radix) yields in the source store recorded
                    // in the scratch header; on=3 (co-located) yields in data.store_nr.
                    // A read-only source's dedicated scratch store is freed by the loop
                    // epilogue's OpFreeScratch, not here (covers break too).
                    let (elem, new_pos) = vector::step_ordered(
                        &data,
                        cur,
                        &self.database.allocations,
                        on & 63 == 4,
                        reverse,
                    );
                    self.put_var(state_var - 8, new_pos);
                    // `finish` bounds the range in the same BYTE-OFFSET unit the cursor
                    // walks in, and 0 means no bound (it is below every valid position,
                    // so it never trips) — which is what an unbounded walk and every
                    // `on = 4` scratch return.  Nothing consulted it here at all, so a
                    // bounded range ran past its end (loft#904).
                    let past = finish != 0
                        && new_pos != i32::MAX as u32
                        && if reverse {
                            new_pos < finish
                        } else {
                            new_pos >= finish
                        };
                    if past {
                        self.put_var(state_var - 12, u32::MAX);
                        new_ref(&data, 0, 0)
                    } else {
                        elem
                    }
                }
                _ => panic!("Not implemented"),
            }
        };
        self.put_stack(cur);
    }

    /// `@FR-I-Resume` — `OpStepKey`: a step of a walk over an index (`on` 1), a sorted (2) or an
    /// ordered (3) that resumes by KEY.  The first step is [`Self::step`]'s; it marks the state
    /// GIVEN (its high word, where the walk kept its end position).  Every later step stands on
    /// the place it gave last while that place still holds the kept key `at`, and otherwise
    /// seeks the first key past it — so a record removed, or one inserted before or after the
    /// walk's place, between two steps moves nothing it gives.  The end is the collection's, or
    /// the end bound `end`, compared by key: a position or record the walk began with may have
    /// moved or gone.
    pub fn step_key(&mut self) {
        let state_var = self.code::<u16>();
        let on = self.code::<u8>();
        let arg = self.code::<u16>();
        let (mut keys, mut at, mut end) = std::mem::take(&mut self.walk_scratch);
        self.code_keys_into(&mut keys);
        let at_n = self.code::<u8>();
        let end_n = self.code::<u8>();
        // The state is addressed from the stack top with every operand on it; read it, and
        // keep its absolute place, before the key values come off.
        let top = self.stack_pos;
        let state_abs = top - u32::from(state_var);
        let cur = self.get_var::<u32>(state_var);
        let finish = self.get_var::<u32>(state_var - 4);
        self.stack_key_into(end_n, &keys, &mut end);
        self.stack_key_into(at_n, &keys, &mut at);
        if finish != WALK_GIVEN {
            let popped = u16::try_from(top - self.stack_pos).unwrap_or(u16::MAX);
            self.step_walk(state_var - popped, on, arg);
            // `step_walk` popped the collection and pushed the element in its place.
            let elem = self.get_stack::<DbRef>();
            // Once an item is given, the place and the end are decided by key — also when this
            // first step met the last record of the range the walk began with.
            if elem.rec != 0 {
                self.put_state(state_abs + 4, WALK_GIVEN);
            }
            self.put_stack(elem);
            self.walk_scratch = (keys, at, end);
            return;
        }
        let data = self.get_stack::<DbRef>();
        let reverse = on & 64 != 0;
        let inclusive = on & 128 != 0;
        let kind = on & 63;
        let next = if data.rec == 0 {
            None
        } else {
            self.resume_by_key(&data, kind, arg, &keys, cur, &at, reverse)
        };
        let elem = match next {
            Some((n, elem))
                if !past_end(
                    &elem,
                    &end,
                    &keys,
                    &self.database.allocations,
                    reverse,
                    inclusive,
                ) =>
            {
                self.put_state(state_abs, n);
                elem
            }
            _ => {
                self.put_state(state_abs + 4, u32::MAX);
                DbRef {
                    store_nr: data.store_nr,
                    rec: 0,
                    pos: if kind == 2 { i32::MAX as u32 } else { 8 },
                }
            }
        };
        self.put_stack(elem);
        self.walk_scratch = (keys, at, end);
    }

    /// `@FR-I-Last` over a walk that resumes by key (`OpWalkLast`): would its next step give
    /// nothing?  [`Self::step_key`]'s operands and its seek, with the walk left where it is.
    pub fn walk_last(&mut self) {
        let state_var = self.code::<u16>();
        let on = self.code::<u8>();
        let arg = self.code::<u16>();
        let (mut keys, mut at, mut end) = std::mem::take(&mut self.walk_scratch);
        self.code_keys_into(&mut keys);
        let at_n = self.code::<u8>();
        let end_n = self.code::<u8>();
        let cur = self.get_var::<u32>(state_var);
        let finish = self.get_var::<u32>(state_var - 4);
        self.stack_key_into(end_n, &keys, &mut end);
        self.stack_key_into(at_n, &keys, &mut at);
        let data = self.get_stack::<DbRef>();
        let last = if finish == u32::MAX || data.rec == 0 {
            true
        } else if finish != WALK_GIVEN {
            // Nothing given yet: a body never reads it here.
            false
        } else {
            let reverse = on & 64 != 0;
            match self.resume_by_key(&data, on & 63, arg, &keys, cur, &at, reverse) {
                Some((_, elem)) => past_end(
                    &elem,
                    &end,
                    &keys,
                    &self.database.allocations,
                    reverse,
                    on & 128 != 0,
                ),
                None => true,
            }
        };
        self.put_stack(last);
        self.walk_scratch = (keys, at, end);
    }

    /// Write `v` into the frame at absolute stack offset `abs` (`put_var`'s own addressing is
    /// relative to the moving stack top).
    fn put_state(&mut self, abs: u32, v: u32) {
        let step = crate::variables::aligned_stack_step(4);
        self.put_var(u16::try_from(self.stack_pos + step - abs).unwrap_or(0), v);
    }

    /// The key list a walk operator carries in its code — per part its type, offset and start —
    /// into `keys`, cleared first.
    fn code_keys_into(&mut self, keys: &mut Vec<Key>) {
        keys.clear();
        let n = self.code::<u8>();
        for _ in 0..n {
            keys.push(Key {
                type_nr: self.code::<i8>(),
                position: self.code::<u16>(),
                start: self.code::<i32>(),
            });
        }
    }

    /// The place after (`reverse`: before) the one a walk gave last, found by key — `cur` while
    /// it still holds the kept key `at`, else the seek — with the element there; `None` past the
    /// collection's end.  `cur` is a record (index), a slot (sorted) or a byte offset (ordered),
    /// as the walk's state holds it.
    #[allow(clippy::too_many_arguments)]
    fn resume_by_key(
        &self,
        data: &DbRef,
        kind: u8,
        arg: u16,
        keys: &[Key],
        cur: u32,
        at: &[Content],
        reverse: bool,
    ) -> Option<(u32, DbRef)> {
        let all = &self.database.allocations;
        if kind == 1 {
            let n = btree::step_by_key(&self.database.bt_hints, data, all, keys, cur, at, reverse);
            return (n != 0).then(|| (n, new_ref(data, n, 8)));
        }
        if kind != 2 && kind != 3 {
            return None;
        }
        // A sorted holds its elements inline (`arg` their size), an ordered their records' numbers.
        let store = crate::keys::store(data, all);
        let vrec = store.collection_rec(data.rec, data.pos);
        let len = if vrec == 0 {
            0
        } else {
            store.get_u32_raw(vrec, 4)
        };
        let elem_at = |slot: u32| -> DbRef {
            if kind == 2 {
                DbRef {
                    store_nr: data.store_nr,
                    rec: vrec,
                    pos: 8 + slot * u32::from(arg),
                }
            } else {
                DbRef {
                    store_nr: data.store_nr,
                    rec: store.get_u32_raw(vrec, 8 + 4 * slot),
                    pos: 8,
                }
            }
        };
        let here = if kind == 2 {
            cur
        } else {
            cur.wrapping_sub(8) / 4
        };
        let holds = cur != i32::MAX as u32
            && here < len
            && crate::keys::key_compare(at, &elem_at(here), all, keys) == std::cmp::Ordering::Equal;
        let find = |before: bool| {
            if kind == 2 {
                vector::sorted_find(data, before, arg, all, keys, at).0
            } else {
                vector::ordered_find(data, before, all, keys, at).0
            }
        };
        let next = if holds {
            if reverse {
                here.checked_sub(1)
            } else {
                Some(here + 1)
            }
        } else if reverse {
            // The one before the first element at or above the kept key.
            find(true).checked_sub(1)
        } else {
            // The first element above it.
            Some(find(false))
        };
        let s = next.filter(|&s| s < len)?;
        Some((if kind == 2 { s } else { 8 + 4 * s }, elem_at(s)))
    }

    /**
    Remove the current value from the iterator. Move the iterator to the previous value.
    # Panics
    When requested on a not-implemented iterator.
    */
    /// `e#remove` — @FR-Col-Remove's in-loop spelling, and the one that also has to say
    /// where the cursor lands: the arms below dispatch on the container's layout, and each
    /// leaves the walk on the element that takes the removed one's place, so a plain
    /// `for e in v { e#remove; }` visits every element exactly once.
    pub fn remove(&mut self) {
        let state_var = self.code::<u16>();
        let on = self.code::<u8>();
        let tp = self.code::<u16>();
        let reverse = on & 64 != 0;
        let cur = self.get_var::<i32>(state_var);
        let data = self.get_stack::<DbRef>();
        // Defense-in-depth: coroutine DbRefs (store_nr == u16::MAX) must not reach remove().
        // The compiler already rejects e#remove on generator iterators (CO1.5c / S24), so this
        // guard only fires if that check is somehow bypassed — preventing release-build corruption.
        assert!(
            data.store_nr != u16::MAX,
            "e#remove on coroutine DbRef — compiler check should have rejected this"
        );
        if data.store_nr == u16::MAX {
            return;
        }
        match on & 63 {
            0 => {
                // vector / array — `tp` is the ELEMENT type, and
                // `remove_vector_at` reads the layout off it.
                //
                // Where the cursor lands next is decided by the DIRECTION, because
                // the shift only touches the elements ABOVE the one removed:
                // forward, the successor moves into slot `cur`, so the cursor must
                // step back to `cur - 1` to visit it; backwards, the next element
                // is `cur - 1` and it has not moved, so the cursor must STAY at
                // `cur` — the step subtracts one either way.  Rewinding forwards
                // (`cur + 1`) revisits the element that shifted down.
                // A refused removal (a locked vector) moved nothing, so the cursor stays.
                let removed = self.database.remove_vector_at(&data, tp, i64::from(cur));
                let n = if reverse || !removed { cur } else { cur - 1 };
                // `iter_var` (`#index`) is `i64` on the stack.  Sign-extend `n` (may be
                // −1 after remove-at-index-0) and write all 8 bytes so the high word
                // cannot leak a stale value (`0xFFFFFFFF`).  `put_var` adds `size_of::<T>()`
                // (8 in both modes) after the DbRef pop (`stack_step(12)`: 12 unaligned,
                // 16 aligned), so thread `stack_step(12)` to keep the offset aligned:
                // `-(stack_step(12) - 8)` = −4 unaligned, −8 aligned.
                self.put_var(state_var - (self.stack_step(12) - 8) as u16, i64::from(n));
            }
            1 => {
                // Use the outer `cur` (read as i32 before the data DbRef was popped).
                // Re-reading `state_var` here would give the wrong slot because `get_stack`
                // already consumed the 12-byte DbRef, shifting the effective slot offset.
                let cur = cur as u32;
                if cur == u32::MAX {
                    return;
                }
                // `get_var` adds no step, so thread `stack_step(12)` for the finish read:
                // `-(stack_step(12) + 4)` = −16 unaligned, −20 aligned.
                let finish = self.get_var::<u32>(state_var - (self.stack_step(12) + 4) as u16);
                // The removal and the cursor it leaves behind are one decision, shared with
                // the native runtime (loft#1272) — `tp` is the Index TYPE, which the shared
                // side turns into the fields offset tree navigation needs.
                match self
                    .database
                    .remove_during_tree_iteration(&data, tp, cur, finish, reverse)
                {
                    // Nothing follows in range; signal end-of-iteration by overwriting the
                    // finish slot (same as step's put_var(state_var-12)).
                    None => self.put_var(state_var - 12, u32::MAX),
                    // Park at the predecessor so the next step() computes next(pred) and
                    // visits it.
                    Some(pred) => self.put_var(state_var - 8, pred),
                }
            }
            2 => {
                // sorted: inline elements, `tp` is the element type; `cur` is an index
                if cur < 0 {
                    return;
                }
                // Same rewind rule as arm 0 — see there.
                let removed = self.database.remove_vector_at(&data, tp, i64::from(cur));
                let n = if reverse || !removed { cur } else { cur - 1 };
                self.put_var(state_var - 8, n);
            }
            3 => {
                // ordered: 4-byte record-id slots, `tp` is the element type; `cur` is
                // a BYTE offset into the slot vector (8, 12, ...), so the slot index
                // it names is `(cur - 8) / 4`.
                if cur < 8 {
                    return;
                }
                // Same rewind rule as arm 0, one slot wide instead of one index.
                let removed = self
                    .database
                    .remove_vector_at(&data, tp, i64::from((cur - 8) / 4));
                let n = if reverse || !removed { cur } else { cur - 4 };
                self.put_var(state_var - 8, n);
            }
            _ => panic!("Not implemented on {on}"),
        }
    }

    pub fn append_copy(&mut self) {
        let tp = self.code::<u16>();
        let count = self.get_stack::<i64>();
        // A count is a TOTAL, and a negative total is not a shorter vector — it is not a
        // vector at all, so it clamps to zero and yields no elements. A bare `as u32`
        // instead turns `[7; -1]` into 4 294 967 295 `copy_block`s that walk off the store
        // until glibc aborts the process.
        // Twin of the C's `loft_vec_append_copy` — keep the two in step, or
        // they disagree on a heap-corrupting input.
        let multiply = count.clamp(0, i64::from(u32::MAX)) as u32;
        let data = self.get_stack::<DbRef>();
        let ctp = self.database.content(tp);
        let size = u32::from(self.database.size(ctp));
        let length = vector::length_vector(&data, &self.database.allocations);
        // `[x; n]` asks for n elements TOTAL and the template is already appended, so
        // `n - 1` more are needed. Adding `n` instead grows the vector one too far and
        // leaves the last slot never written — `[7; 3]` then reads back as length 4 with
        // garbage in it.
        //
        // `n == 0` is the same statement taken to its end: the template must go too, and
        // the early return keeps `0..(multiply - 1)` from running on a `u32`, where zero
        // wraps to 4 294 967 295 `copy_block`s that walk off the store and abort in
        // glibc's allocator.
        if multiply == 0 {
            let store = crate::keys::mut_store(&data, &mut self.database.allocations);
            let vec_rec = store.get_u32_raw(data.rec, data.pos);
            let len_now = store.get_u32_raw(vec_rec, 4);
            store.set_u32_raw(vec_rec, 4, len_now.saturating_sub(1));
            return;
        }
        let extra = multiply - 1;
        if extra == 0 {
            return; // the template alone already IS the answer
        }
        vector::vector_append(&data, size, &mut self.database.allocations);
        self.database.vector_set_size(&data, extra, size);
        // Re-read the backing record AFTER the resize: growing the vector can move it,
        // and both ends of the copy live inside it.
        let v_rec =
            crate::keys::store(&data, &self.database.allocations).get_u32_raw(data.rec, data.pos);
        self.database
            .fill_from_template(&data, v_rec, length, extra, size, ctp);
    }

    pub fn copy_record(&mut self) {
        // @PLN118 arc B — mark the deep-copy so the gen-detector classifies a stale read here
        // (a copy reading a stale sub-ref) apart from a plain deref (a premature free). The
        // source-record pops below are exactly where a stale `Vec3` sub-field surfaces.
        let mark = crate::keys::uaf_gen_enabled();
        if mark {
            crate::keys::uaf_copy_enter(&mut self.database.checks);
        }
        let raw_tp = self.code::<u16>();
        let to = self.get_stack::<DbRef>();
        let data = self.get_stack::<DbRef>();
        self.do_copy_record(data, to, raw_tp);
        if mark {
            crate::keys::uaf_copy_exit(&mut self.database.checks);
        }
    }

    /// Core of `OpCopyRecord` / `OpCopyRefOrNull`: deep-copy record `data` into
    /// the already-allocated destination `to`.  `raw_tp`'s high bit (`0x8000`)
    /// frees the source store after the copy (#120).  Factored so the nullable
    /// struct-return ABI-B path (`copy_ref_or_null`) reuses the non-null branch.
    #[expect(clippy::too_many_lines, reason = "inherited")]
    fn do_copy_record(&mut self, data: DbRef, to: DbRef, raw_tp: u16) {
        // Issue #120: high bit of tp signals "free source store after copy"; the next bit
        // says the destination is fresh (`keys::COPY_FRESH_DEST`).
        let free_source = raw_tp & crate::keys::COPY_FREE_SOURCE != 0;
        let fresh_dest = raw_tp & crate::keys::COPY_FRESH_DEST != 0;
        let tp = raw_tp & crate::keys::COPY_TP_MASK;
        // True alias copy is a no-op.  When `data` and `to` refer to the SAME slot
        // (full DbRef equality), `remove_claims + copy_block + copy_claims` would free
        // nested heap records before `copy_block` can read them.  Short-circuit before
        // any destructive op so callers that pass aliased src/dst (e.g. ref_return-promoted
        // callees whose return aliases their hidden buffer arg) stay safe.  C's
        // `loft_copy_record` has the same gate.
        if data == to {
            // free_source is suppressed (data.store_nr == to.store_nr); nothing more to do.
            let _ = free_source;
            return;
        }
        // A NULL source (`store_nr == u16::MAX` sentinel) has no store to read; indexing
        // `allocations[65535]` would panic.  Leave a non-fresh destination unchanged and
        // mark a fresh destination absent (`Stores::copy_null_into`).  (For a nullable
        // `__nullable<S>` element the parser emits the discriminant-0 store rather than
        // `OpCopyRecord`.)
        if data.store_nr == u16::MAX {
            // A FRESH destination is written absent instead (`Stores::copy_null_into`).
            self.database.copy_null_into(&to, raw_tp);
            return;
        }
        // @FR-L-Null, the DESTINATION half of the same question (loft#1374's boundary).  A
        // read naming no record answers `nullref`, so an out-of-range element write
        // (`w.es[9] = e` on a one-element vector) hands this a null PLACE.  There is nothing
        // to write into, so the write is dropped — which is what the language already says
        // such a write does.  Without it `store_mut` indexes `allocations[65535]` and the
        // process dies on a program the compiler accepted.  The source half above and this
        // one are one rule read from its two ends.
        if to.store_nr == u16::MAX {
            if free_source {
                self.database.release_copy_source(&data, &to);
            }
            if to.absence_unreported() {
                self.raise_recoverable(crate::runtime_error::RuntimeErrorKind::WriteDropped);
            }
            return;
        }
        // `@FR-H-SwapIn` — a given-up source copied into a reset root is the stores exchanged:
        // no copy runs, so none is reported below.
        if free_source && self.database.try_swap_in(&data, &to, tp) {
            self.database.allocations[to.store_nr as usize].last_op_at = self.code_pos;
            return;
        }
        // The exchange moved the source's parse errors with its records; a copy brings them.
        self.database.deliver_parse_errors(&data, &to, tp);
        // `@FR-Const-Foreign` — a VECTOR read out of a foreign store (a mapped file, a library's
        // buffer) is copied element by element, as a bind of it copies (`OpAppendVector`):
        // its bytes lie outside the store's own blocks, where the record copy below would
        // read a record that is not there.  An element append of mapped bytes
        // (`v += [file_map(p) ?? []]`) panicked on a corrupt reference.
        if let Some(crate::database::Parts::Vector(elem)) =
            self.database.types.get(tp as usize).map(|t| &t.parts)
            && (data.store_nr as usize) < self.database.allocations.len()
            && self.database.allocations[data.store_nr as usize].is_foreign()
        {
            let elem = *elem;
            self.database.vector_add(&to, &data, elem);
            return;
        }
        // @PLN90 phase 1 — make the copy visible. A real record deep-copy is about to
        // run (the no-op-alias and null cases returned above). LOFT_COPY_DUMP prints one
        // line per executed structure copy so we can inventory every copy + map it to its
        // source line (the runtime ground truth the compile-time decision must cover).
        if crate::keys::copy_dump_enabled() {
            let line = self
                .line_numbers
                .range(..=self.code_pos)
                .next_back()
                .map_or(0, |(_, &v)| v);
            eprintln!("[copy] record       line={line}  tp={tp}");
        }
        // cluster-462 tool-gap #1 — name the premature-free op: when the copy
        // SOURCE is read while its store is still freed (the operand-stack stale
        // ref the LOFT_UAF frame scan misses), report the source, the line that
        // freed it, and the copy site.  Gated on LOFT_UAF; capped to avoid flood.
        if crate::keys::uaf_any_enabled()
            && (data.store_nr as usize) < self.database.allocations.len()
            && !self.database.allocations[data.store_nr as usize].live
        {
            let first = self.database.run.first_report(
                crate::database::RunReport::LeakNamed,
                data.store_nr,
                0,
                0,
            );
            if first {
                let line_of = |ln: &std::collections::BTreeMap<u32, u32>, pc: u32| -> u32 {
                    ln.range(..=pc).next_back().map_or(0, |(_, &v)| v)
                };
                let copy_line = line_of(&self.line_numbers, self.code_pos);
                let copy_d_nr = self.call_stack.last().map_or(u32::MAX, |f| f.d_nr);
                let (free_pc, free_line, free_d_nr, free_op) =
                    crate::keys::uaf_freed_pc(&self.database.checks, data.store_nr)
                        .map_or((0, 0, u32::MAX, u16::MAX), |(pc, d, op)| {
                            (pc, line_of(&self.line_numbers, pc), d, op)
                        });
                eprintln!(
                    "[uaf-src] OpCopyRecord reads FREED source store #{} (rec={},pos={},tp={tp}) \
                     at copy-site pc={} (line {copy_line}, fn d_nr={copy_d_nr}); that store was \
                     last freed at pc={free_pc} (line {free_line}, fn d_nr={free_d_nr}, op={free_op})",
                    data.store_nr, data.rec, data.pos, self.code_pos,
                );
            }
        }
        // (b) cluster-462 LOFT_UAF_REUSE — the REUSED case the free-check above misses:
        // the source slot is LIVE (free=false) but `validate_claims` finds it structurally
        // invalid for `tp` (out-of-range rec/pos, broken interior edges), i.e. it was
        // freed-then-reused as a DIFFERENT record since the source ref was minted. That is
        // the stale-reused read behind the post-reuse SIGSEGV (#462 @ sim.loft:3546) —
        // named here, before the faulting copy. `validate_claims` is bounds-checked (it
        // reports, never faults). Deduped by store slot.
        if crate::keys::uaf_reuse_enabled()
            && data.rec != 0
            && (data.store_nr as usize) < self.database.allocations.len()
            && self.database.allocations[data.store_nr as usize].live
        {
            let mut problems = 0u32;
            self.database
                .validate_claims(&data, tp, "uaf-reuse-src", &mut problems);
            if problems > 0 {
                let first = self.database.run.first_report(
                    crate::database::RunReport::ReuseNamed,
                    data.store_nr,
                    0,
                    0,
                );
                if first {
                    let line = self
                        .line_numbers
                        .range(..=self.code_pos)
                        .next_back()
                        .map_or(0, |(_, &v)| v);
                    let cur_kt = self.database.allocations[data.store_nr as usize].known_type;
                    eprintln!(
                        "[uaf-reuse] OpCopyRecord source store #{} (rec={},pos={}) is LIVE but \
                         STRUCTURALLY INVALID for tp={tp} ({problems} broken edge(s); slot now \
                         holds known_type={cur_kt}) — freed-then-reused-as-different, a stale read \
                         at copy-site pc={} (line {line})",
                        data.store_nr, data.rec, data.pos, self.code_pos,
                    );
                }
            }
        }
        if std::env::var("LOFT_TRACE_CR").is_ok() {
            let src_w = if data.rec != 0 {
                self.database.store(&data).get_int(data.rec, data.pos)
            } else {
                -1
            };
            let src_data_ptr = if data.rec != 0 {
                self.database
                    .store(&data)
                    .get_u32_raw(data.rec, data.pos + 8)
            } else {
                0
            };
            let src_vec0 = if src_data_ptr != 0 {
                let len = self.database.store(&data).get_u32_raw(src_data_ptr, 4);
                if len > 0 {
                    self.database.store(&data).get_int(src_data_ptr, 8)
                } else {
                    -3
                }
            } else {
                -4
            };
            let dst_w_before = if to.rec != 0 {
                self.database.store(&to).get_int(to.rec, to.pos)
            } else {
                -1
            };
            eprintln!(
                "[cr] OpCopyRecord src=#{}@{},{} (w={src_w} data_ptr={src_data_ptr} vec0={src_vec0}) dst=#{}@{},{} (w_before={dst_w_before}) tp={tp} free_src={free_source}",
                data.store_nr, data.rec, data.pos, to.store_nr, to.rec, to.pos,
            );
        }
        if std::env::var("LOFT_TRACE_CR").is_ok() {
            // #306 — bounds-checked pre-walk of both records' claim graphs;
            // names the first broken interior edge instead of faulting on it.
            let mut problems = 0u32;
            self.database
                .validate_claims(&data, tp, "src", &mut problems);
            self.database.validate_claims(&to, tp, "dst", &mut problems);
            if problems > 0 {
                eprintln!(
                    "[cr-check] {problems} broken edge(s) found before copy \
                     src=#{}.{},{} dst=#{}.{},{} tp={tp}",
                    data.store_nr, data.rec, data.pos, to.store_nr, to.rec, to.pos,
                );
            }
        }
        let code_pos = self.code_pos;
        let size = u32::from(self.database.size(tp));
        // free any nested vectors/strings already owned by the destination
        // before overwriting it, to prevent double-free and leaks when a struct
        // field containing a nested vector is reassigned.
        if !fresh_dest {
            self.database.remove_claims(&to, tp);
        }
        self.database.copy_block(&data, &to, size);
        self.database.copy_claims(&data, &to, tp);
        // LOFT_WATCH_STORE (cluster-462 write-watch) — name the copy that leaves a garbage
        // text-ptr in the watched store; src_oob says propagated-vs-introduced-here.
        self.database
            .watch_oob_text(&to, tp, Some(&data), "copy_record");
        if std::env::var("LOFT_TRACE_CR").is_ok() {
            let dst_w = self.database.store(&to).get_int(to.rec, to.pos);
            let dst_data_ptr = self.database.store(&to).get_u32_raw(to.rec, to.pos + 8);
            eprintln!(
                "[cr]   AFTER copy: dst=#{}@{},{} w={dst_w} data_ptr={dst_data_ptr}",
                to.store_nr, to.rec, to.pos,
            );
            if dst_data_ptr != 0 {
                let len = self.database.store(&to).get_u32_raw(dst_data_ptr, 4);
                let first = if len > 0 {
                    self.database.store(&to).get_int(dst_data_ptr, 8)
                } else {
                    -2
                };
                eprintln!("[cr]   AFTER copy: dst.vec_rec={dst_data_ptr} len={len} [0]={first}");
            }
        }
        // `LOFT_LOG=copy_check`: warn if the deep copy changed any nested
        // collection length (before the source-free below, so src is intact).
        // Call-site-gated so production pays only a branch-predicted cached
        // read, not a function call, when the mode is off.
        if self.database.copy_check_enabled() {
            self.database
                .report_copy_mismatches(&data, &to, tp, "copy_record");
        }
        // Record which bytecode position performed this deep copy.
        self.database.allocations[to.store_nr as usize].last_op_at = code_pos;
        // Issue #120: free the source store after deep copy when the caller
        // knows the source is a temporary (callee's return store) that would
        // otherwise leak because is_ret_work_ref suppresses its OpFreeRef.
        if free_source {
            self.database.release_copy_source(&data, &to);
        }
    }

    /// `OpCopyRefOrNull` — the ABI-B caller path for `v = call()` where the
    /// callee has a heap parameter and returns a struct-OR-null.  Pops the call
    /// result `src`; the destination variable `pos` already holds a freshly
    /// allocated record (emitted `OpDatabase` just before).  When `src` is the
    /// null sentinel (`store_nr == u16::MAX`), a plain `OpCopyRecord` would index
    /// `allocations[u16::MAX]` and panic — and even guarded it would leave the
    /// pre-allocated record bound, so `v == null` (which tests `rec == 0`) would
    /// read false.  So: free the pre-allocated record and bind the sentinel into
    /// the slot, making `v` genuinely null.  Otherwise deep-copy as usual.
    pub fn copy_ref_or_null(&mut self) {
        let pos = self.code::<u16>();
        let raw_tp = self.code::<u16>();
        let src = self.get_stack::<DbRef>();
        // `rec == 0` is the absence test, not `store_nr == u16::MAX` — the doc above already
        // says so ("`v == null` … tests `rec == 0`") while the guard asked the narrower
        // question.  A read that names no record answers `nullref` (`DbRef::or_null`,
        // @FR-L-Null), whose `rec` is 0 as well, so this test is total over every source a
        // call can hand back; reading the `store_nr` alone left `k = v[oob]` deep-copying
        // from a record that was not there, so `k` came back holding the pre-allocated
        // record's uninitialised bytes instead of null (loft#823).
        if src.rec == 0 {
            // Null return: reclaim the pre-allocated destination record and bind
            // the null sentinel so `v == null` holds.
            //
            // The sentinel is `DbRef::NULL` — the value `OpNullRefSentinel` pushes and
            // `OpRefIsNull` tests for (`store_nr == u16::MAX`).  `Stores::null()` is not
            // it: that ALLOCATES a store and hands back a ref into it, so the slot read as
            // present to `== null` while rendering as null, and one store leaked per null
            // result (loft#1346, the interpreter's nullable-record reassign copy).
            let dst = self.get_var::<DbRef>(pos);
            if dst.store_nr != u16::MAX {
                self.database.free(&dst);
            }
            *self.mut_var::<DbRef>(pos) = DbRef::NULL;
            return;
        }
        let dst = self.get_var::<DbRef>(pos);
        // @PLN150 — `COPY_FREE_SOURCE` claims the source is a callee's fresh temporary nobody
        // else frees.  When the value came back through a fn-ref that is a PER-RUN fact, and
        // `release_fnref_bufs` has just answered it with the `alloc_serial` comparison no
        // static dep list can make.  A store that predates the call is a capture: copy from it
        // and leave it alone.  Measured without this: `fn fwd(f, v) -> P { r = f(v); r }` over
        // a capture-returning lambda frees the CALLER'S capture on the first call and reads
        // freed bytes on every one after (`plans/150-fnref-return-ownership`).
        // Whether this copy is an exchange site (`ReBind::exchange`, no `OpDatabase` before it)
        // is what the bytecode says, before a borrowed answer clears the flag below: that
        // clearing decides whether the source may be given up, not whether the destination
        // still needs a store or a reset.
        let exchange_site = raw_tp & crate::keys::COPY_FREE_SOURCE != 0;
        // @PLN239 P4 S6a — an exchange whose answer the callee never made: the copy lands in
        // the kept store and gives no source up.
        let raw_tp = if raw_tp & crate::keys::COPY_EXCHANGE_KEEPS_SOURCE
            == crate::keys::COPY_EXCHANGE_KEEPS_SOURCE
        {
            raw_tp & crate::keys::COPY_TP_MASK
        } else {
            raw_tp
        };
        let raw_tp = match self.take_fnref_borrowed_return() {
            Some(b) if b.store_nr == src.store_nr && !crate::keys::no_fnref_borrowed_return() => {
                raw_tp & !crate::keys::COPY_FREE_SOURCE
            }
            _ => raw_tp,
        };
        // STORE_MODEL D43 — `ReBind::exchange`: no `OpDatabase` reset the destination, which
        // still holds `v`'s old value.  A given-up answer is exchanged into it as it stands,
        // `v`'s old tree leaving with the released slot (`@FR-H-SwapRebind`); refused, the store
        // is reset here as `OpDatabase` would reset it, and the copy lands in it.  A destination
        // holding its root alone is the copy's ordinary case.
        let tp = raw_tp & crate::keys::COPY_TP_MASK;
        // An exchange whose variable the statement before released (a free the scope pass put
        // there, which resets the slot) has no store to exchange into: the copy makes a fresh
        // one first, as the `OpDatabase` an ordinary copy is preceded by does.
        let mut dst = dst;
        if exchange_site
            && (dst.store_nr == u16::MAX
                || (dst.store_nr as usize) >= self.database.allocations.len()
                || !self.database.allocations[dst.store_nr as usize].live)
        {
            *self.mut_var::<DbRef>(pos) = DbRef::NULL;
            let code_pos = self.code_pos;
            self.alloc_record_at(pos, tp, code_pos);
            dst = self.get_var::<DbRef>(pos);
        }
        if exchange_site
            && dst.store_nr != u16::MAX
            && (dst.rec, dst.pos) == (1, 8)
            && (dst.store_nr as usize) < self.database.allocations.len()
            && self.database.allocations[dst.store_nr as usize].live
            && !self.database.allocations[dst.store_nr as usize].holds_only_root()
        {
            if src.store_nr == dst.store_nr {
                return;
            }
            // A borrowed answer (a capture the call handed back) is copied, never taken.
            if raw_tp & crate::keys::COPY_FREE_SOURCE != 0
                && self.database.try_swap_rebind(&src, &dst, tp)
            {
                // The released slot holds `v`'s old tree, freed by the exchange as the C
                // runtime's `loft_swap_in` frees it.
                return;
            }
            let code_pos = self.code_pos;
            let size = self.database.enum_parent_size(tp);
            self.alloc_record_into(&dst, tp, size, code_pos, false, true);
        }
        self.do_copy_record(src, dst, raw_tp);
    }

    /// @PLN85 `OpBindOrCopy` — bind a `Join` call return into the owned slot `pos`
    /// with the runtime arg-aliasing GUARD the `ownership_of` oracle witnesses.
    /// Stack (top first): `witness` (the argument the return may borrow, = the
    /// oracle's resolved `base`), then `src` (the call result).
    ///
    /// - `src` aliases `witness`'s store → it is the BORROW arm of the `??` join:
    ///   deep-copy into a fresh store at `pos` so the append's source-free hits the
    ///   copy, not the borrowed element;
    /// - else `src` is fresh (the OWNED arm) → adopt it directly, so the source-free
    ///   correctly frees this owned store.
    ///
    /// A static gate cannot choose — the same call returns owned on one branch,
    /// borrowed on the other; the store-identity check resolves it per execution.
    pub fn bind_or_copy(&mut self) {
        let pos = self.code::<u16>();
        let raw_tp = self.code::<u16>();
        let code_pos = self.code_pos;
        let witness = self.get_stack::<DbRef>();
        let src = self.get_stack::<DbRef>();
        if src.store_nr != u16::MAX && src.store_nr == witness.store_nr {
            // BORROW arm — materialise: `raw_tp`'s `0x8000` source-free bit applies to
            // the COPY, not the fresh allocation, so mask it for `alloc_record_at`.
            self.alloc_record_at(pos, raw_tp & 0x7fff, code_pos);
            let new_dst = self.get_var::<DbRef>(pos);
            self.do_copy_record(src, new_dst, raw_tp);
        } else {
            // OWNED arm (or null) — adopt the store directly.
            *self.mut_var::<DbRef>(pos) = src;
        }
    }

    /// `OpBindFnRefResult` — bind the record a fn-ref call with an UNRESOLVED target handed
    /// back into the owned slot `pos` (`@FR-O-Owner`, `@FR-B-Copy`, `@FR-O-Unknown`).
    ///
    /// No static fact says whose store that is: the target is chosen at run time, and a fn
    /// type records nothing about what its function's return borrows (`@FR-O-Opaque`).
    /// `release_fnref_bufs` has just answered it for this one call, by the `alloc_serial`
    /// stamp against the snapshot taken when the call began:
    ///
    /// - a store that PREDATES the call is a capture or an argument, owned further up — copy
    ///   it into a fresh store at `pos`, and leave the source alone;
    /// - anything else was minted by the call (its own mint, or the buffer this call site
    ///   allocated) — adopt it, and take it OFF this frame's hand-up list, so the local is its
    ///   one owner and its free at scope exit is the release.  Left on the list as well, the
    ///   store had two owners, and the list held one entry per call until the frame ended.
    ///
    /// A null `src` is adopted as the null it is.
    pub fn bind_fn_ref_result(&mut self) {
        let pos = self.code::<u16>();
        let tp = self.code::<u16>();
        let code_pos = self.code_pos;
        let src = self.get_stack::<DbRef>();
        let borrowed = self
            .take_fnref_borrowed_return()
            .is_some_and(|b| b.store_nr == src.store_nr);
        if borrowed && src.rec != 0 {
            self.alloc_record_at(pos, tp, code_pos);
            let new_dst = self.get_var::<DbRef>(pos);
            self.do_copy_record(src, new_dst, tp);
            return;
        }
        if src.store_nr != u16::MAX {
            self.disown_fnref_buf(src.store_nr);
        }
        *self.mut_var::<DbRef>(pos) = src;
    }

    /// Deep-copy a keyed collection (`sorted`/`hash`/`index`) into a
    /// keyed-collection LOCAL `dest`, replacing its prior contents.  Unlike
    /// `copy_record` there is NO `copy_block`: a keyed local's slot is a
    /// `DbRef` to a dedicated store whose collection header lives at
    /// `(store, 1, 8)`, so `remove_claims(dest)` (free + reset) followed by
    /// `copy_claims(src, dest, tp)` (per-kind rebuild of the bucket/tree
    /// index) is the complete, correct copy.  `tp` is the SPECIFIC keyed
    /// type id; its `0x8000` high bit frees the source store after the copy
    /// (set by the parser for fresh-storage RHS like `s = build()`).
    pub fn replace_keyed(&mut self) {
        let raw_tp = self.code::<u16>();
        let free_source = raw_tp & 0x8000 != 0;
        let tp = raw_tp & 0x7FFF;
        let dest = self.get_stack::<DbRef>();
        let src = self.get_stack::<DbRef>();
        // loft#1150 — an ABSENT source copies NOTHING.  A `-> hash<T[k]>?` that answers
        // `null` reaches here as the `u16::MAX` sentinel, and `copy_claims` dereferences the
        // source store: `allocations[65535]` panicked on both backends.  The destination is
        // left exactly as it was, which is what makes this the whole fix — a nullable keyed
        // local's `Set(v, Null)` lowers to the sentinel, so skipping the copy leaves it
        // absent, and a NON-null destination keeps the empty store that same `Set` allocated
        // for it.  The FREE leg below has carried this guard all along, for the same reason
        // and in the same words; only the COPY was missing it.
        if src.store_nr == u16::MAX {
            self.database.remove_claims(&dest, tp);
            self.database.mark_collection_absent(&dest);
            return;
        }
        // `@FR-B-Copy` — a source that IS the destination (`a = add(a, x)`, where `add` writes
        // its parameter and hands it back) is already the value the bind copies.  Clearing
        // the destination first emptied the source with it: every keyed kind read back empty
        // while the vector twin kept its elements, on both backends.
        if src == dest {
            return;
        }
        // `@FR-H-SwapIn`'s keyed clause — a source the bind gives up (`h = build(…)`) is the
        // value the copy would rebuild, and its whole store is that value: the two stores
        // exchange contents and the slot left holding the old collection is released, where
        // the copy rebuilt every element and bucket and then freed the source.
        if free_source && self.database.try_swap_keyed(&src, &dest, tp) {
            return;
        }
        self.database.remove_claims(&dest, tp);
        self.database.copy_claims(&src, &dest, tp);
        if self.database.copy_check_enabled() {
            self.database
                .report_copy_mismatches(&src, &dest, tp, "replace_keyed");
        }
        if free_source
            && src.store_nr != dest.store_nr
            // Sentinel guard: the `allocations[..]` prechecks below index by store_nr.
            && src.store_nr != u16::MAX
            && !self.database.is_stack_store(src.store_nr)
            && self.database.allocations[src.store_nr as usize].live
            && !self.database.allocations[src.store_nr as usize].is_locked()
        {
            self.database.free(&src);
        }
    }

    /// `coll[key] = value` insert-or-replace into a keyed collection.
    /// `OpSetKeyed(coll, value, tp, no_keys)` + the subscript's keys on the
    /// stack (loft#1716, `Col-Assign`): `tp`'s `0x8000` bit frees `value`'s store after the
    /// deep copy (caller temp).
    pub fn set_keyed(&mut self) {
        let raw_tp = self.code::<u16>();
        let free_source = raw_tp & 0x8000 != 0;
        let db_tp = raw_tp & 0x7FFF;
        let no_keys = self.code::<u8>();
        let key = self.stack_keys(db_tp, no_keys);
        let value = self.get_stack::<DbRef>();
        let coll = self.get_stack::<DbRef>();
        self.database
            .set_keyed(&coll, &value, db_tp, &key, free_source);
    }

    pub fn hash_add(&mut self) {
        let tp = self.code::<u16>();
        let rec = self.get_stack::<DbRef>();
        let data = self.get_stack::<DbRef>();
        hash::add(
            &data,
            &rec,
            &mut self.database.allocations,
            &self.database.types[tp as usize].keys,
        );
    }

    /// Remove one record from a keyed collection.
    ///
    /// `tp`'s [`CLEAR_KEYED_VIEW`] bit says UNLINK ONLY — the same convention
    /// `OpClearKeyed` and `OpSetKeyed` use on theirs. It marks the members of a
    /// linked collection group that the removal passes through on its way to the
    /// one that frees (loft#900): every member must let the record go, and the
    /// record must be freed once, after the last unlink has read its key out of it.
    pub fn hash_remove(&mut self) {
        let raw = self.code::<u16>();
        let tp = raw & !crate::database::CLEAR_KEYED_VIEW;
        let rec = self.get_stack::<DbRef>();
        let data = self.get_stack::<DbRef>();
        if rec.rec != 0 {
            if raw & crate::database::CLEAR_KEYED_VIEW == 0 {
                self.database.remove_owned(&data, &rec, tp);
            } else {
                self.database.remove(&data, &rec, tp);
            }
        }
    }

    pub(super) fn read_key(&mut self, full: bool) -> (u16, Vec<Content>) {
        let db_tp = self.code::<u16>();
        let no_keys = if full {
            self.database.get_keys(db_tp).len() as u8
        } else {
            self.code::<u8>()
        };
        (db_tp, self.stack_keys(db_tp, no_keys))
    }

    /// The first `no_keys` keys of `db_tp`, popped off the stack — the one reader both a
    /// keyed lookup (`OpGetRecord`) and a keyed assignment (`OpSetKeyed`) use.
    pub(super) fn stack_keys(&mut self, db_tp: u16, no_keys: u8) -> Vec<Content> {
        // The kinds are copied out of the schema's cached list (`@FR-R-KeyList`) so the pops
        // below may borrow `self`; a key of more than eight values takes the heap.
        let mut inline = [0u16; 8];
        let spilled: Vec<u16>;
        let keys: &[u16] = {
            let all = self.database.get_keys(db_tp);
            let n = all.len().min(no_keys as usize);
            if n <= inline.len() {
                inline[..n].copy_from_slice(&all[..n]);
                &inline[..n]
            } else {
                spilled = all[..n].to_vec();
                &spilled
            }
        };
        let mut key = Vec::with_capacity(keys.len());
        for k in keys {
            match k {
                0 | 1 => key.push(Content::Long(self.get_stack::<i64>())),
                2 => key.push(Content::Single(self.get_stack::<f32>())),
                3 => key.push(Content::Float(self.get_stack::<f64>())),
                4 => key.push(Content::Long(i64::from(self.get_stack::<bool>()))),
                5 => key.push(Content::Str(self.string())),
                6 => key.push(Content::Long(i64::from(self.get_stack::<u32>()))),
                _ => {
                    // Narrow integer storage (`Parts::Int` / `Short` / `ShortRaw` /
                    // `Byte`) — the lookup value is still an `i64` on the stack
                    // even when the field's storage is narrower; pop 8 bytes so
                    // subsequent stack reads stay aligned.
                    match &self.database.types[*k as usize].parts {
                        crate::database::Parts::Int(_, _)
                        | crate::database::Parts::IntRaw(_, _)
                        | crate::database::Parts::Short(_, _)
                        | crate::database::Parts::ShortRaw(_, _)
                        | crate::database::Parts::Byte(_, _) => {
                            key.push(Content::Long(self.get_stack::<i64>()));
                        }
                        _ => key.push(Content::Long(i64::from(self.get_stack::<u8>()))),
                    }
                }
            }
            // We assume that all none-base types are enumerate types.
        }
        key
    }

    pub fn finish_record(&mut self) {
        // Same copy-context mark as `copy_record` (`finish` deep-copies the source
        // record into a parent field; a stale source pop here is a copy-incomplete).
        let mark = crate::keys::uaf_gen_enabled();
        if mark {
            crate::keys::uaf_copy_enter(&mut self.database.checks);
        }
        let parent_tp = self.code::<u16>();
        let fld = self.code::<u16>();
        let record = self.get_stack::<DbRef>();
        let data = self.get_stack::<DbRef>();
        self.database.record_finish(&data, &record, parent_tp, fld);
        if mark {
            crate::keys::uaf_copy_exit(&mut self.database.checks);
        }
    }

    pub fn db_from_text(&mut self, val: &str, db_tp: u16) -> DbRef {
        self.database.record_from_text(val, db_tp)
    }

    pub fn insert_vector(&mut self) {
        let size = self.code::<u16>();
        let db_tp = self.code::<u16>();
        let index = self.get_stack::<i64>();
        let r = self.get_stack::<DbRef>();
        let new_value = self
            .database
            .insert_vector_element(&r, u32::from(size), index, db_tp);
        self.put_stack(new_value);
    }
}

/// `OpStepKey`'s mark in the high word of a walk's state once its first item is given: the walk
/// then decides its place and its end by key.  `u32::MAX` there is "done".
const WALK_GIVEN: u32 = u32::MAX - 1;

/// `@FR-I-Resume` — is `elem` past the walk's end bound `end` (empty: no bound)?  Forward the
/// bound is the `till` one, exclusive unless `inclusive`; walking `rev` it is the `from` one,
/// always inclusive.  A bound shorter than the key compares its prefix, as the range does.
fn past_end(
    elem: &DbRef,
    end: &[Content],
    keys: &[Key],
    stores: &[crate::store::Store],
    reverse: bool,
    inclusive: bool,
) -> bool {
    if end.is_empty() {
        return false;
    }
    let c = crate::keys::key_compare(end, elem, stores, keys);
    if reverse {
        c == std::cmp::Ordering::Greater
    } else if inclusive {
        c == std::cmp::Ordering::Less
    } else {
        c != std::cmp::Ordering::Greater
    }
}
