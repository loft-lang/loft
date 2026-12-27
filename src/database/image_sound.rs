// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I70 — Database subsystem: the one walk that says whether a store's numbers hold

//! `@FR-S-Sound` — the numbers INSIDE a store, followed from a value under its type and
//! checked before they are believed.
//!
//! ONE walk, [`Stores::validate_claims`], asked wherever the question comes up: by
//! `store_verify`, by every loader (`store_load` and the URL loaders, before anything else
//! reads the image: @C178), and by the copy diagnostics.  It
//! never follows a number it has not checked: a record number must name a claimed block,
//! and what each kind keeps in a block must lie inside that block.  Every load pays for it
//! once, so code reading a loaded store never tests a length (`@FR-R-Header`).

use crate::database::{Field, Parts, Stores};
use crate::keys::DbRef;
use crate::store::Store;

/// Where the walk is, for the report: a chain on the stack, rendered only when a number
/// does not hold, so a walk over a million sound elements formats nothing.
#[derive(Clone, Copy)]
struct Path<'a> {
    up: Option<&'a Path<'a>>,
    at: Seg<'a>,
}

#[derive(Clone, Copy)]
enum Seg<'a> {
    Root(&'a str),
    Field(&'a str),
    Index(u32),
    Entry(u32),
    Inline,
    Child,
    Target,
    Deeper,
}

/// Who holds a record of an image: `Private`, one slot (a text, a vector's body, a table, a
/// tree), or the record is one value of type `tp`, held where `at` says.
#[derive(Clone, Copy, PartialEq)]
enum Held {
    Private,
    Value { tp: u16, at: Place },
}

/// The field a value is the whole of: field `field` (from 1) of struct value `value`, in the
/// linked group `group` of that struct, whose collections share their elements.  All 0 for a
/// value that is no field, or whose field is in no group.
#[derive(Clone, Copy, Default, PartialEq)]
struct Place {
    value: u32,
    group: u16,
    field: u16,
}

/// What the walk found and what it left for later.  The places stored references name are
/// kept each with the type the reference reads it as, once per place and type, so references
/// that form a ring or a long chain end the walk instead of deepening it.
#[derive(Default)]
struct Targets {
    queue: Vec<(DbRef, u16)>,
    seen: std::collections::HashSet<(u16, u32, u32, u16)>,
    /// The values [`MAX_DEPTH`] levels down, each with its type and the records entered on the
    /// way to it: walked from here, the last one first, so a list of any length is followed
    /// without a stack as deep as it.
    deeper: Vec<(DbRef, u16, Nest)>,
    /// `@FR-S-Sound` — each record of an image and who holds it, at the record's first use.
    /// `None` for a value in use, whose references may name a place inside a value.
    held: Option<std::collections::HashMap<u32, Held>>,
    /// The struct values walked so far, which number [`Place::value`].
    values: u32,
    /// `(store, table)` of each inline hash table written with its entries at their buckets
    /// (`hash::DENSE` absent): sound as written, and converted by the loader that adopts it.
    older_inline: Vec<(u16, u32)>,
    /// The `File` records of an image that is not adopted yet ([`Own::Image`]).
    files: Vec<DbRef>,
}

/// What a loader changes in an image the walk found sound, before a program reads it.
#[derive(Default)]
pub struct Adopt {
    /// The inline hash tables written with their entries at their buckets, as `(store, table)`:
    /// made dense (`hash::inline_densify`).
    pub older_inline: Vec<(u16, u32)>,
    /// The `File` records: the handle each names was the writing process's, so it is cleared
    /// and the record opens its own on first use (`@FR-H-Handle`).
    pub files: Vec<DbRef>,
}

impl std::fmt::Display for Path<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(up) = self.up {
            up.fmt(f)?;
        }
        match self.at {
            Seg::Root(name) => f.write_str(name),
            Seg::Field(name) => write!(f, ".{name}"),
            Seg::Index(i) => write!(f, "[{i}]"),
            Seg::Entry(rec) => write!(f, "{{#{rec}}}"),
            Seg::Inline => f.write_str("{inline}"),
            Seg::Child => f.write_str("->child"),
            Seg::Target => f.write_str("->target"),
            Seg::Deeper => f.write_str("->…"),
        }
    }
}

/// What a stored reference's store number is read against.
#[derive(Clone, Copy)]
pub enum Own {
    /// A value in use: a reference into its own store carries that store's number, and one
    /// into another store is as sound as that store's number.
    Live,
    /// An image that is not adopted yet: its references still carry the number of the slot
    /// it was written from, which the load re-points once the walk has passed
    /// (`rebase_stored_refs`).  `None` is an image that records no such slot, and any
    /// other store is not part of the file.
    Image(Option<u16>),
    /// An image under another layout, walked before it is converted.  Its layout may predate
    /// the record of which collections form a linked group, so collections of one struct value
    /// may share elements of one type: the conversion files each collection's own copy.
    OldImage(Option<u16>),
}

impl Own {
    /// Whether what is walked is an image that is not adopted yet.
    fn image(self) -> bool {
        !matches!(self, Own::Live)
    }

    /// Whether a stored reference with store number `sn`, read in store `walked`, names a
    /// place of that same store.
    fn here(self, sn: u32, walked: u16) -> bool {
        match self {
            Own::Image(from) | Own::OldImage(from) => {
                from.is_some_and(|from| sn == u32::from(from))
            }
            Own::Live => sn == u32::from(walked),
        }
    }
}

/// How many levels the walk follows on its own stack; what lies deeper goes on
/// [`Targets::deeper`].  No nest is refused for its depth.
const MAX_DEPTH: u32 = 4096;

/// How far down the walk is: the levels on this stack, and the records entered since the root.
/// A path that enters more records than the store has words enters one twice: a ring of
/// records naming each other.
#[derive(Clone, Copy, Default)]
struct Nest {
    depth: u32,
    records: u32,
    place: Place,
}

impl Nest {
    /// One level down, into another record (or the same one again) where `enters`.
    fn below(self, enters: bool) -> Nest {
        Nest {
            depth: self.depth + 1,
            records: self.records.saturating_add(u32::from(enters)),
            place: Place::default(),
        }
    }

    /// One level down on this stack, over the same value: what holds it stays the same.
    fn same_value(self) -> Nest {
        Nest {
            depth: self.depth + 1,
            ..self
        }
    }
}

/// The words of the claimed block that starts at `rec`, or `None` when `rec` names no
/// record: past the store, inside a block, or a free block's.
fn block(store: &Store, rec: u32) -> Option<u32> {
    store.claimed_words(rec)
}

fn held_twice(rec: u32) -> String {
    format!("record {rec} is held by two values")
}

impl Stores {
    /// `@FR-S-Sound` — follow the value at `rec`, of type `tp`, and report on stderr (as
    /// `[cr-check] <path>: …`) each number that does not hold, counting them in `problems`;
    /// the walk stops past eight.  It dereferences nothing it has not checked.
    pub fn validate_claims(&self, rec: &DbRef, tp: u16, path: &str, problems: &mut u32) {
        let _ = self.validate_image_claims(rec, tp, path, problems, Own::Live);
    }

    /// [`Self::validate_claims`], told what a stored reference's store number means ([`Own`]).
    /// Answers what the loader changes before the image is read ([`Adopt`]).
    pub fn validate_image_claims(
        &self,
        rec: &DbRef,
        tp: u16,
        path: &str,
        problems: &mut u32,
        own: Own,
    ) -> Adopt {
        let root = Path {
            up: None,
            at: Seg::Root(path),
        };
        let targets = std::cell::RefCell::new(Targets {
            held: own.image().then(|| {
                let root = Held::Value {
                    tp,
                    at: Place::default(),
                };
                std::collections::HashMap::from([(rec.rec, root)])
            }),
            ..Targets::default()
        });
        self.claims_walk(rec, tp, &root, problems, Nest::default(), own, &targets);
        self.claims_walk_deeper(&root, problems, own, &targets);
        // What a stored reference names is read as the type the reference says.  In an image
        // every record has its holder by now, so the reference must name a value held as that
        // type, which the walk has seen.  A value in use may be referenced inside another one:
        // that place is walked as the type.
        let target = Path {
            up: Some(&root),
            at: Seg::Target,
        };
        while *problems <= 8 {
            let Some((to, t)) = targets.borrow_mut().queue.pop() else {
                break;
            };
            if let Some(held) = &targets.borrow().held {
                let whole = to.pos == crate::store::RECORD_PAYLOAD
                    && matches!(held.get(&to.rec), Some(Held::Value { tp, .. }) if *tp == t);
                if !whole {
                    crate::loft_eprintln!(
                        "[cr-check] {path}: stored reference names byte {} of record {}, where no \
                         value of its type is kept",
                        to.pos,
                        to.rec
                    );
                    *problems += 1;
                }
                continue;
            }
            self.claims_walk(&to, t, &target, problems, Nest::default(), own, &targets);
            self.claims_walk_deeper(&target, problems, own, &targets);
        }
        let t = targets.into_inner();
        Adopt {
            older_inline: t.older_inline,
            files: t.files,
        }
    }

    /// Walk what [`Self::claims_walk`] left for later, with a stack of its own each.
    fn claims_walk_deeper(
        &self,
        path: &Path,
        problems: &mut u32,
        own: Own,
        targets: &std::cell::RefCell<Targets>,
    ) {
        let path = Path {
            up: Some(path),
            at: Seg::Deeper,
        };
        while *problems <= 8 {
            let Some((at, tp, nest)) = targets.borrow_mut().deeper.pop() else {
                break;
            };
            let nest = Nest { depth: 0, ..nest };
            self.claims_walk(&at, tp, &path, problems, nest, own, targets);
        }
    }

    /// Whether a value of `tp` holds anything the walk reads: a vector of plain numbers is
    /// sound by its length alone, and its elements are not visited one by one.
    fn holds_numbers(&self, tp: u16) -> bool {
        match self.types.get(tp as usize).map(|t| &t.parts) {
            Some(Parts::Base) => tp == 5,
            Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) => {
                fields.iter().any(|f| self.holds_numbers(f.content))
            }
            Some(
                Parts::Byte(_, _)
                | Parts::Short(_, _)
                | Parts::Int(_, _)
                | Parts::ShortRaw(_, _)
                | Parts::IntRaw(_, _),
            ) => false,
            _ => true,
        }
    }

    /// `@FR-S-Sound` — record `rec` of an image is one slot's alone, and this is its first use.
    fn hold(targets: &std::cell::RefCell<Targets>, rec: u32) -> Result<(), String> {
        let mut t = targets.borrow_mut();
        let Some(held) = &mut t.held else {
            return Ok(());
        };
        if held.insert(rec, Held::Private).is_some() {
            return Err(held_twice(rec));
        }
        Ok(())
    }

    /// `@FR-S-Sound` — record `rec` of an image is a value of type `tp`, held by the field
    /// `at` names.  Answers whether this is its first use, so that it is walked once.  A
    /// second one is sound only from a later collection of the same linked group of the same
    /// struct value (`@FR-Col-Group`): those share their elements.
    fn hold_value(
        targets: &std::cell::RefCell<Targets>,
        rec: u32,
        tp: u16,
        at: Place,
    ) -> Result<bool, String> {
        let mut t = targets.borrow_mut();
        let Some(held) = &mut t.held else {
            return Ok(true);
        };
        match held.insert(rec, Held::Value { tp, at }) {
            None => Ok(true),
            Some(Held::Value { tp: was, at: first })
                if was == tp
                    && at.group != 0
                    && (first.value, first.group) == (at.value, at.group)
                    && first.field < at.field =>
            {
                Ok(false)
            }
            Some(_) => Err(held_twice(rec)),
        }
    }

    /// The place the stored reference at `field` names, when it is one of this store's and
    /// the reference's own checks (`Parts::DbRef`) passed: a whole `target` must lie inside
    /// the record from that byte, and the place is queued to be walked as a `target`.  A
    /// reference that fails its own checks was reported there, and is not followed.
    #[allow(clippy::too_many_arguments)] // the walk's position and what it knows of the image
    fn queue_target(
        &self,
        store: &Store,
        field: &DbRef,
        target: u16,
        own: Own,
        targets: &std::cell::RefCell<Targets>,
        problems: &mut u32,
        bad: &impl Fn(&mut u32, String),
    ) {
        let sn = store.read::<u32>(field.rec, field.pos);
        let to = store.read::<u32>(field.rec, field.pos + 4);
        let at_byte = store.read::<u32>(field.rec, field.pos + 8);
        if to == 0 || !own.here(sn, field.store_nr) {
            return;
        }
        let Some(words) = block(store, to) else {
            return;
        };
        if at_byte < 8 || u64::from(at_byte) >= u64::from(words) * 8 {
            return;
        }
        let size = self.size(target);
        if u64::from(at_byte) + u64::from(size) > u64::from(words) * 8 {
            bad(
                problems,
                format!(
                    "stored reference names byte {at_byte} of record {to}, which holds {words} \
                     words: no room for its {size}-byte target"
                ),
            );
            return;
        }
        let mut t = targets.borrow_mut();
        if t.seen.insert((field.store_nr, to, at_byte, target)) {
            t.queue.push((
                DbRef {
                    store_nr: field.store_nr,
                    rec: to,
                    pos: at_byte,
                },
                target,
            ));
        }
    }

    #[expect(clippy::too_many_lines, reason = "one arm per kind of the type")]
    #[allow(clippy::too_many_arguments)] // the walk's position and what it knows of the image
    fn claims_walk(
        &self,
        rec: &DbRef,
        tp: u16,
        path: &Path,
        problems: &mut u32,
        nest: Nest,
        own: Own,
        targets: &std::cell::RefCell<Targets>,
    ) {
        if *problems > 8 {
            return;
        }
        let bad = |problems: &mut u32, why: String| {
            crate::loft_eprintln!("[cr-check] {path}: {why}");
            *problems += 1;
        };
        if nest.depth > MAX_DEPTH {
            let later = (*rec, tp, nest);
            targets.borrow_mut().deeper.push(later);
            return;
        }
        if rec.store_nr as usize >= self.allocations.len() {
            bad(
                problems,
                format!(
                    "ref #{}.{},{} — store out of range",
                    rec.store_nr, rec.rec, rec.pos
                ),
            );
            return;
        }
        let store = &self.allocations[rec.store_nr as usize];
        if !store.live {
            bad(
                problems,
                format!(
                    "ref #{}.{},{} — store FREED",
                    rec.store_nr, rec.rec, rec.pos
                ),
            );
            return;
        }
        let cap = store.capacity_words();
        if nest.records > cap {
            bad(problems, "records that name each other".to_string());
            return;
        }
        if (tp as usize) >= self.types.len() {
            bad(problems, format!("type {tp} out of range"));
            return;
        }
        // The value itself lies inside the store, whatever it is: every arm reads it.
        let size = u64::from(self.size(tp)).max(1);
        if rec.rec >= cap || u64::from(rec.rec) * 8 + u64::from(rec.pos) + size > u64::from(cap) * 8
        {
            bad(
                problems,
                format!(
                    "ref #{}.{},{} — beyond store capacity ({cap} words)",
                    rec.store_nr, rec.rec, rec.pos
                ),
            );
            return;
        }
        let at = |rec_nr: u32, pos: u32| DbRef {
            store_nr: rec.store_nr,
            rec: rec_nr,
            pos,
        };
        let step = |seg: Seg<'_>, to: &DbRef, tp: u16, problems: &mut u32| {
            let below = Path {
                up: Some(path),
                at: seg,
            };
            let nest = nest.below(!matches!(seg, Seg::Field(_)));
            self.claims_walk(to, tp, &below, problems, nest, own, targets);
        };
        // One slot's own record: false, and reported, where another holds it already.
        let hold = |problems: &mut u32, rec: u32| match Self::hold(targets, rec) {
            Ok(()) => true,
            Err(why) => {
                bad(problems, why);
                false
            }
        };
        // An element or a child in a record of its own: whether to walk it.
        let hold_value = |problems: &mut u32, rec: u32, tp: u16, at: Place| match Self::hold_value(
            targets, rec, tp, at,
        ) {
            Ok(first) => first,
            Err(why) => {
                bad(problems, why);
                false
            }
        };
        match &self.types[tp as usize].parts {
            Parts::Base if tp == 5 => {
                let cur = store.read::<u32>(rec.rec, rec.pos);
                // 0 and the forms above `i32::MAX` name no record (`Store::get_str`).
                if cur == 0 || cur > i32::MAX as u32 {
                    return;
                }
                let Some(words) = block(store, cur) else {
                    bad(problems, format!("text record {cur} is not a record"));
                    return;
                };
                if !hold(problems, cur) {
                    return;
                }
                let len = store.read::<u32>(cur, 4);
                if 8 + u64::from(len) > u64::from(words) * 8 {
                    bad(
                        problems,
                        format!("text record {cur} says {len} bytes and is {words} words"),
                    );
                } else if std::str::from_utf8(&store.read_span(cur, 8, len)).is_err() {
                    bad(problems, format!("text record {cur} is not UTF-8"));
                }
            }
            Parts::Struct(fields) | Parts::EnumValue(_, fields) => {
                if own.image() && self.types[tp as usize].name == "File" {
                    targets.borrow_mut().files.push(*rec);
                }
                let value = {
                    let mut t = targets.borrow_mut();
                    t.values += 1;
                    t.values
                };
                for (i, f) in fields.iter().enumerate() {
                    if self.holds_numbers(f.content) {
                        let to = at(rec.rec, rec.pos + u32::from(f.position));
                        let below = Path {
                            up: Some(path),
                            at: Seg::Field(&f.name),
                        };
                        let group = match own {
                            Own::OldImage(_) => 1,
                            _ => Field::group_owner(fields, i).map_or(0, |o| o as u16 + 1),
                        };
                        let place = Place {
                            value,
                            group,
                            field: i as u16 + 1,
                        };
                        let nest = Nest {
                            place,
                            ..nest.below(false)
                        };
                        self.claims_walk(&to, f.content, &below, problems, nest, own, targets);
                        // A stored reference is a field (a vector cannot hold one), so its
                        // target type is known only here: the place it names must hold a
                        // whole value of it, and is walked as one (`targets`).
                        if f.target != u16::MAX
                            && matches!(self.types[f.content as usize].parts, Parts::DbRef)
                        {
                            self.queue_target(store, &to, f.target, own, targets, problems, &bad);
                        }
                    }
                }
            }
            // Every collection's slot holds 0 for an empty one and `DbRef::ABSENT_REC` for a null
            // one, and neither names a record.
            Parts::Vector(v) | Parts::Sorted(v, _) => {
                let cur = store.read::<u32>(rec.rec, rec.pos);
                if cur == 0 || cur == DbRef::ABSENT_REC {
                    return;
                }
                let Some(words) = block(store, cur) else {
                    bad(problems, format!("vector record {cur} is not a record"));
                    return;
                };
                if !hold(problems, cur) {
                    return;
                }
                let len = store.read::<u32>(cur, 4);
                let size = u32::from(self.size(*v));
                if 8 + u64::from(len) * u64::from(size) > u64::from(words) * 8 {
                    bad(
                        problems,
                        format!(
                            "vector record {cur} says {len} elements of {size} bytes and is \
                         {words} words"
                        ),
                    );
                    return;
                }
                if self.holds_numbers(*v) {
                    for i in 0..len {
                        step(Seg::Index(i), &at(cur, 8 + size * i), *v, problems);
                        if *problems > 8 {
                            return;
                        }
                    }
                }
            }
            Parts::ChildRec(ct) => {
                let r = store.read::<u32>(rec.rec, rec.pos);
                if r == 0 {
                    return;
                }
                let Some(words) = block(store, r) else {
                    bad(problems, format!("child record {r} is not a record"));
                    return;
                };
                if 8 + u64::from(self.size(*ct)) > u64::from(words) * 8 {
                    bad(
                        problems,
                        format!("child record {r} is {words} words, too small for its type"),
                    );
                    return;
                }
                if hold_value(problems, r, *ct, Place::default()) {
                    step(Seg::Child, &at(r, 8), *ct, problems);
                }
            }
            Parts::Enum(values) => {
                // Mirrors `copy_claims`' Enum arm (direct index, no -1 shift).  A byte names a
                // variant (1 to their count) or is null (0, 255).
                let byte = store.read::<u8>(rec.rec, rec.pos);
                let e_nr = i32::from(byte) - 1;
                if e_nr >= 0 && (e_nr as usize) < values.len() {
                    let etp = values[e_nr as usize].0;
                    if etp != u16::MAX {
                        self.claims_walk(rec, etp, path, problems, nest.same_value(), own, targets);
                    }
                } else if byte != 0 && byte != 255 {
                    bad(
                        problems,
                        format!("enum byte {byte} at record {} names no variant", rec.rec),
                    );
                }
            }
            Parts::Hash(v, _) => {
                // The table's layout is checked whole before an entry of it is believed
                // (`hash::sound`): every entry it names then lies inside a record, and an
                // insert after the load writes only where the layout says.
                let cur = store.read::<u32>(rec.rec, rec.pos);
                if cur == 0 || cur == DbRef::ABSENT_REC {
                    return;
                }
                let Some(room) = block(store, cur) else {
                    bad(problems, format!("hash table record {cur} is not a record"));
                    return;
                };
                if !hold(problems, cur) {
                    return;
                }
                match crate::hash::sound(store, cur, room, u32::from(self.size(*v))) {
                    Ok(entries) => {
                        if crate::hash::written_at_buckets(store, cur) {
                            targets.borrow_mut().older_inline.push((rec.store_nr, cur));
                        }
                        for block in entries.blocks {
                            if !hold(problems, block) {
                                return;
                            }
                        }
                        for (entry, pos) in entries.inside {
                            let seg = if entry == cur {
                                Seg::Inline
                            } else {
                                Seg::Entry(entry)
                            };
                            step(seg, &at(entry, pos), *v, problems);
                            if *problems > 8 {
                                return;
                            }
                        }
                        for entry in entries.records {
                            if hold_value(problems, entry, *v, nest.place) {
                                let to = at(entry, crate::store::RECORD_PAYLOAD);
                                step(Seg::Entry(entry), &to, *v, problems);
                            }
                            if *problems > 8 {
                                return;
                            }
                        }
                    }
                    Err(why) => bad(problems, why),
                }
            }
            // An ARRAY / ORDERED holds a record of element REFERENCES.
            Parts::Array(v) | Parts::Ordered(v, _) => {
                let cur = store.read::<u32>(rec.rec, rec.pos);
                if cur == 0 || cur == DbRef::ABSENT_REC {
                    return;
                }
                let Some(words) = block(store, cur) else {
                    bad(problems, format!("array record {cur} is not a record"));
                    return;
                };
                if !hold(problems, cur) {
                    return;
                }
                let len = store.read::<u32>(cur, 4);
                if 8 + u64::from(len) * 4 > u64::from(words) * 8 {
                    bad(
                        problems,
                        format!("array record {cur} says {len} elements and is {words} words"),
                    );
                    return;
                }
                for i in 0..len {
                    let elm = store.read::<u32>(cur, 8 + 4 * i);
                    if elm == 0 {
                        continue;
                    }
                    let fits = block(store, elm)
                        .is_some_and(|w| 8 + u64::from(self.size(*v)) <= u64::from(w) * 8);
                    if !fits {
                        bad(
                            problems,
                            format!(
                                "array element {i} is said to be record {elm}, which is not one that holds it"
                            ),
                        );
                        return;
                    }
                    if hold_value(problems, elm, *v, nest.place) {
                        step(Seg::Index(i), &at(elm, 8), *v, problems);
                    }
                    if *problems > 8 {
                        return;
                    }
                }
            }
            // A SPATIAL / TRIE slot names its tree record.  The tree's shape is checked whole
            // before a node of it is believed (`radix_tree::sound`), and every record a leaf
            // names — and the record a trie keeps for its null key — is then a record that
            // holds an element, walked as one.
            Parts::Radix(v, _) | Parts::Trie(v, _) => {
                let cur = store.read::<u32>(rec.rec, rec.pos);
                if cur == 0 || cur == DbRef::ABSENT_REC {
                    return;
                }
                let Some(words) = block(store, cur) else {
                    bad(problems, format!("tree record {cur} is not a record"));
                    return;
                };
                if !hold(problems, cur) {
                    return;
                }
                let mut rows = match crate::radix_tree::sound(store, cur, words) {
                    Ok(rows) => rows,
                    Err(why) => {
                        bad(problems, why);
                        return;
                    }
                };
                if matches!(&self.types[tp as usize].parts, Parts::Trie(_, _)) {
                    // The word is the record, tagged; untagged it is an older layout's
                    // node capacity and names no record (`trie_db::slot_rec`).
                    let null_key =
                        crate::trie_db::slot_rec(store.read::<u32>(cur, crate::radix_tree::SLOT));
                    if null_key != 0 {
                        rows.push(null_key);
                    }
                }
                let need = u64::from(crate::store::RECORD_PAYLOAD) + u64::from(self.size(*v));
                for row in rows {
                    match block(store, row) {
                        Some(w) if need <= u64::from(w) * 8 => {
                            if hold_value(problems, row, *v, nest.place) {
                                let to = at(row, crate::store::RECORD_PAYLOAD);
                                step(Seg::Entry(row), &to, *v, problems);
                            }
                        }
                        Some(w) => bad(
                            problems,
                            format!(
                                "tree leaf record {row} holds {w} words, less than its element"
                            ),
                        ),
                        None => bad(problems, format!("tree leaf record {row} is not a record")),
                    }
                    if *problems > 8 {
                        return;
                    }
                }
            }
            // A stored reference: a store, a record and a place in it.  One into this store
            // names a record of it and a place inside that record; the field that holds it
            // knows its target type, and has the place walked as that type (`queue_target`).
            // One into another store is checked for its store number, the only part readable
            // from here — and an image that is not adopted yet holds none: the other store
            // is not part of the file.
            Parts::DbRef => {
                let sn = store.read::<u32>(rec.rec, rec.pos);
                let to = store.read::<u32>(rec.rec, rec.pos + 4);
                let at_byte = store.read::<u32>(rec.rec, rec.pos + 8);
                let here = own.here(sn, rec.store_nr);
                if to == 0 || here && self.reference_removed(rec.store_nr, to) {
                    // A null reference, whatever its store number says, or one that reads null:
                    // the record it named was removed (`@FR-H-Removed`).  An image has no
                    // removed records (`@FR-S-Side`).
                } else if here {
                    match block(store, to) {
                        None => bad(
                            problems,
                            format!("stored reference names record {to}, which is not a record"),
                        ),
                        Some(words)
                            if at_byte < 8 || u64::from(at_byte) >= u64::from(words) * 8 =>
                        {
                            bad(
                                problems,
                                format!(
                                    "stored reference names byte {at_byte} of record {to}, \
                                     which holds {words} words"
                                ),
                            );
                        }
                        Some(_) => {}
                    }
                } else if own.image() {
                    bad(
                        problems,
                        format!(
                            "stored reference names store #{sn}, which is not part of the file"
                        ),
                    );
                } else if sn != u32::from(u16::MAX) && sn as usize >= self.allocations.len() {
                    bad(
                        problems,
                        format!("stored DbRef names store #{sn}, out of range"),
                    );
                }
            }
            // An INDEX slot names the arena record its tree lives in.  The tree's shape is
            // checked whole before a node of it is believed (`btree::sound`), and every
            // record a leaf names is then a record that holds an element, walked as one —
            // also where another collection of a group holds the same records, since a
            // tree cannot say which of them it shares.
            Parts::Index(v, _) => {
                let cur = store.read::<u32>(rec.rec, rec.pos);
                if cur == 0 || cur == DbRef::ABSENT_REC {
                    return;
                }
                let Some(words) = block(store, cur) else {
                    bad(problems, format!("index arena {cur} is not a record"));
                    return;
                };
                if !hold(problems, cur) {
                    return;
                }
                let rows =
                    match crate::btree::sound(store, cur, words, &self.types[tp as usize].keys) {
                        Ok(rows) => rows,
                        Err(why) => {
                            bad(problems, why);
                            return;
                        }
                    };
                let need = u64::from(crate::store::RECORD_PAYLOAD) + u64::from(self.size(*v));
                for row in rows {
                    match block(store, row) {
                        Some(w) if need <= u64::from(w) * 8 => {
                            if hold_value(problems, row, *v, nest.place) {
                                let to = at(row, crate::store::RECORD_PAYLOAD);
                                step(Seg::Entry(row), &to, *v, problems);
                            }
                        }
                        Some(w) => bad(
                            problems,
                            format!("index record {row} holds {w} words, less than its element"),
                        ),
                        None => bad(problems, format!("index record {row} is not a record")),
                    }
                    if *problems > 8 {
                        return;
                    }
                }
            }
            // Deliberately nothing: the narrow-integer kinds and a non-text `Base` hold
            // VALUES, not claims.
            Parts::Byte(_, _)
            | Parts::Short(_, _)
            | Parts::Int(_, _)
            | Parts::IntRaw(_, _)
            | Parts::ShortRaw(_, _)
            | Parts::Base => {}
        }
    }
}
