// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! `@FR-H-RefHome` — is a second name for a record inside an answer still read after that
//! answer ended?
//!
//! `c` took a call's answer over and `h` got a copy or a part of it, with a reference into it.  The
//! next value of `c` ends the record that reference names, and so does the end of the block `c`
//! lives in.  That is no fault by itself: `h` may be read before, or be copied anew before it is
//! read again.  One walk over the body, in the order it runs, follows what `h` holds on some path, and
//! asks at every use of `h` what that is.  What the walk does not know counts as a read, which can
//! only refuse.
//!
//! The walk runs once for each `reference<T>` that lies in the record of `h` itself: writing one anew
//! (`h.doc = &x`, `h.part = y`) replaces that one alone, and a read through another says nothing
//! about it.

use super::{Walk, known_op};
use crate::data::{Block, Type, Value};
use crate::database::Parts;

/// What `h` holds on some path that comes here; a place no path comes to has none of these.
type State = u8;
/// The reference, and its record lives.
const HELD: State = 1;
/// The reference, and its record ended.
const ENDED: State = 2;
/// Another name may see the record through `h`.
const SHARED: State = 4;

/// Which reference in `h` is followed: the one at this byte of its record, or (`None`) every one
/// that lies elsewhere, in a list or in a variant.
type Slot = Option<u16>;

/// What gives the holder being judged a reference.
#[derive(Clone, Copy)]
pub(super) struct Copied {
    value: *const Value,
    /// The one reference that is written, where it is no copy of a record.
    only: Option<Slot>,
}

impl Copied {
    /// The copy of the record `value`.
    pub(super) fn whole(value: &Value) -> Copied {
        Copied {
            value: std::ptr::from_ref(value),
            only: None,
        }
    }
}

struct Reads<'a, 'w> {
    walk: &'a Walk<'w>,
    h: u16,
    slot: Slot,
    /// The variable the answer is in, where it has a name.
    c: Option<u16>,
    /// The block `c` ends with, where `h` lasts longer.
    block: Option<*const Block>,
    /// While the walk is in that block: how many loops a `break` or `continue` in it may name that
    /// leave the block.  A loop's own body is one of them.
    within: Option<usize>,
    /// The value whose copy gives `h` the reference.
    copied: *const Value,
    /// What that copy gives it: a reference to a record that lives, or one that ended already.
    taken: State,
    /// The copies made of an ended reference that are being followed, this one among them.
    followed: Vec<*const Value>,
    /// Per loop around the current node, what its `break`s and its `continue`s leave with.
    loops: Vec<[State; 2]>,
    found: bool,
}

impl Walk<'_> {
    /// May anything look through `h` after the record that the copy being walked gave it a
    /// reference to ended: by a new value of `c`, or with the block at `lives`?
    pub(super) fn read_once_ended(&self, h: u16, c: Option<u16>, lives: Option<&[u32]>) -> bool {
        let Some(Copied {
            value: copied,
            only,
        }) = self.copying
        else {
            return true;
        };
        if !self.followable(h) || c.is_some_and(|c| self.hidden(c) || self.function.is_argument(c))
        {
            return true;
        }
        let code = &self.data.body(self.d_nr).code;
        let block = match lives {
            None => None,
            Some(path) => match block_around(code, copied, path.len()) {
                None => return true,
                found => found,
            },
        };
        let slots = only.map_or_else(|| self.slots(h), |slot| vec![slot]);
        slots.into_iter().any(|slot| {
            let mut reads = Reads {
                walk: self,
                h,
                slot,
                c,
                block,
                within: None,
                copied,
                taken: HELD,
                followed: vec![copied],
                loops: Vec::new(),
                found: false,
            };
            reads.run(code, 0);
            reads.found
        })
    }

    /// The write of `value` into the reference at `at` of `place`, where that lies in `h` itself.
    pub(super) fn written_ref(
        &self,
        place: &Value,
        at: &Value,
        h: u16,
        value: &Value,
    ) -> Option<Copied> {
        let at = self.ref_at(place, at, h)?;
        Some(Copied {
            value: std::ptr::from_ref(value),
            only: Some(self.slot_at(at, h)),
        })
    }

    /// The reference at byte `at` of `h`.  One of a variant has a byte that no reference of the
    /// record itself lies at.
    fn slot_at(&self, at: u16, h: u16) -> Slot {
        self.slots(h).contains(&Some(at)).then_some(at)
    }

    /// Every reference a value of the type of `h` may hold.
    fn slots(&self, h: u16) -> Vec<Slot> {
        let mut at = Vec::new();
        let elsewhere = match self.record_type(&Value::Var(h)) {
            Some(tp) => self.inline_refs(tp, 0, &mut at),
            None => true,
        };
        let rest = (elsewhere || at.is_empty()).then_some(None);
        at.into_iter().map(Some).chain(rest).collect()
    }

    /// Adds to `at` the bytes of the references that lie in a record of type `tp` which itself
    /// starts at `from`.  Answers whether it may hold one elsewhere.
    fn inline_refs(&self, tp: u16, from: u16, at: &mut Vec<u16>) -> bool {
        let Some(Parts::Struct(fields) | Parts::EnumValue(_, fields)) =
            self.database.types.get(tp as usize).map(|t| &t.parts)
        else {
            return !self.database.tree_holds_no_stored_refs(tp, &mut Vec::new());
        };
        let mut elsewhere = false;
        for f in fields {
            let start = from + f.position;
            if self
                .database
                .reference_field_name(tp, f.position)
                .is_some_and(|name| name == f.name)
            {
                at.push(start);
            } else {
                elsewhere |= self.inline_refs(f.content, start, at);
            }
        }
        elsewhere
    }

    /// May the reference `slot` of `h` lie in `place`, the record `h` itself or a part of it?
    fn holds_slot(&self, place: &Value, h: u16, slot: Slot) -> bool {
        self.slot_in(place, h, slot).is_some()
    }

    /// The reference `slot` of `h` as the record at `place` has it, `place` being `h` or a part.
    fn slot_in(&self, place: &Value, h: u16, slot: Slot) -> Option<Slot> {
        let Some((_, from)) = self.fixed_place(place).filter(|&(v, _)| v == h) else {
            return Some(None);
        };
        let Some(tp) = self.record_type(place) else {
            return Some(None);
        };
        let mut at = Vec::new();
        let elsewhere = self.inline_refs(tp, 0, &mut at);
        match slot {
            None => elsewhere.then_some(None),
            Some(s) => {
                let inside = s.checked_sub(from)?;
                at.contains(&inside).then_some(Some(inside))
            }
        }
    }

    /// Does `n` look at a reference of `h` other than `slot` (`h.other`), or at a part that has none
    /// of its place?
    fn beside(&self, n: &Value, h: u16, slot: Slot) -> bool {
        let Value::Call(d, args) = n.unspan() else {
            return false;
        };
        match (self.data.def(*d).name(), args.as_slice()) {
            ("OpGetDbRef", [place, at, ..]) => self
                .ref_at(place, at, h)
                .is_some_and(|at| slot != self.slot_at(at, h)),
            ("OpGetField", _) => self.own_place(n, h) && !self.holds_slot(n, h, slot),
            _ => false,
        }
    }

    /// The byte in `h` of the reference at `at` of `place`, where `place` lies in `h`.
    fn ref_at(&self, place: &Value, at: &Value, h: u16) -> Option<u16> {
        let (_, from) = self.fixed_place(place).filter(|&(v, _)| v == h)?;
        let Value::Int(at) = at.unspan() else {
            return None;
        };
        from.checked_add(u16::try_from(*at).ok()?)
    }

    /// The argument of call `n` that is written, where `n` gives the reference `slot` of `h` another
    /// value: `h.doc = &x`, or `h.part = y` for the part it lies in.
    fn renews(&self, n: &Value, h: u16, slot: Slot) -> Option<usize> {
        let (Value::Call(d, args), Some(s)) = (n.unspan(), slot) else {
            return None;
        };
        match (self.data.def(*d).name(), args.as_slice()) {
            ("OpSetDbRef", [place, at, _]) => (self.ref_at(place, at, h) == Some(s)).then_some(0),
            ("OpCopyRecord", [_, to, ..]) => {
                (self.own_place(to, h) && self.holds_slot(to, h, slot)).then_some(1)
            }
            _ => None,
        }
    }

    /// Is every use of `h` in the body's text?  A hook of `h` runs after the last statement, and may
    /// read the record.
    fn followable(&self, h: u16) -> bool {
        let type_def = self.data.type_def_nr(self.function.tp(h).base());
        !self.hidden(h)
            && !self.function.is_argument(h)
            && type_def != u32::MAX
            && !self.data.owns_droppable(type_def)
    }

    /// Does `n` make a holder of its own out of `h`, a copy (`d = h`) or a part (`d = h.b`)?  What
    /// that one keeps is judged where it is made.
    fn holder_of<'v>(&self, n: &'v Value, h: u16) -> Option<(u16, &'v Value)> {
        let Value::Set(w, rhs) = n.unspan() else {
            return None;
        };
        let part = matches!(rhs.unspan(), Value::Call(op, _)
            if self.data.def(*op).name() == "OpGetField")
            && self.own_place(rhs, h)
            && self.function.tp(*w).depend().contains(&h)
            && matches!(self.function.tp(*w).base(), Type::Reference(..));
        let whole = matches!(rhs.unspan(), Value::Var(v) if *v == h) && self.copies_whole(*w, rhs);
        (*w != h && (part || whole)).then_some((*w, rhs.as_ref()))
    }

    /// Does `node` use `h` only for plain values of its own (`h.k`, `h.r.label`) and for its other
    /// references, so that no record the reference `slot` names is read or handed on?
    fn keeps_closed(&self, node: &Value, h: u16, slot: Slot) -> bool {
        if self.beside(node, h, slot) {
            return true;
        }
        match node.unspan() {
            Value::Var(w) => *w != h,
            Value::Call(d, args) => {
                let def = self.data.def(*d);
                // A copy hands on every reference of what it copies.
                let plain = def.name().starts_with("Op")
                    && def.name() != "OpCopyRecord"
                    && !matches!(
                        def.returned().base(),
                        Type::Reference(..) | Type::Vector(..) | Type::Enum(_, true, _)
                    )
                    && known_op(def.name(), 0);
                args.iter().enumerate().all(|(i, a)| {
                    (i == 0 && plain && self.own_place(a, h)) || self.keeps_closed(a, h, slot)
                })
            }
            other => {
                let mut ok = true;
                other.for_each_child(&mut |c| ok &= self.keeps_closed(c, h, slot));
                ok
            }
        }
    }

    /// Is `place` the record `h` itself or a field that lies in it?
    fn own_place(&self, place: &Value, h: u16) -> bool {
        self.fixed_place(place).is_some_and(|(v, _)| v == h)
    }
}

/// The block at depth `depth` of those around the value `copied`, the body's own being the first.
fn block_around(code: &Value, copied: *const Value, depth: usize) -> Option<*const Block> {
    fn find(n: &Value, copied: *const Value, around: &mut Vec<*const Block>) -> bool {
        if std::ptr::eq(n, copied) || std::ptr::eq(n.unspan(), copied) {
            return true;
        }
        let n = n.unspan();
        let block = match n {
            Value::Block(b) | Value::Loop(b) => Some(std::ptr::from_ref::<Block>(b)),
            _ => None,
        };
        around.extend(block);
        let mut found = false;
        n.for_each_child(&mut |k| found = found || find(k, copied, around));
        if !found && block.is_some() {
            around.pop();
        }
        found
    }
    let mut around = Vec::new();
    if !find(code, copied, &mut around) {
        return None;
    }
    depth.checked_sub(1).and_then(|d| around.get(d).copied())
}

impl Reads<'_, '_> {
    /// Runs `n` from `st`: what `h` holds after it.
    fn run(&mut self, n: &Value, st: State) -> State {
        let steps = matches!(
            n.unspan(),
            Value::Block(_) | Value::Insert(_) | Value::Loop(_) | Value::If(..)
        );
        if !steps && !self.moves(n) {
            return self.read(n, st);
        }
        match n.unspan() {
            Value::Block(b) => self.body(b, st),
            Value::Insert(ops) => self.list(ops, st),
            Value::Loop(b) => {
                let mut start = st;
                loop {
                    self.loops.push([0, 0]);
                    let end = self.body(b, start);
                    let [left, again] = self.loops.pop().unwrap_or([0, 0]);
                    let next = start | end | again;
                    if next == start {
                        return left;
                    }
                    start = next;
                }
            }
            Value::If(test, yes, no) => {
                let st = self.run(test, st);
                self.run(yes, st) | self.run(no, st)
            }
            Value::Break(out) => self.leave(*out, 0, st),
            Value::Continue(out) => self.leave(*out, 1, st),
            Value::Return(value) => {
                self.run(value, st);
                0
            }
            Value::Set(w, rhs) => {
                let st = self.run(rhs, st);
                if *w == self.h {
                    // Another value for the whole of `h`: the reference is gone.
                    let taken = if self.is_copied(rhs) { self.taken } else { 0 };
                    taken | (st & SHARED)
                } else if Some(*w) == self.c {
                    self.end(st)
                } else {
                    st
                }
            }
            Value::Call(_, args) => self.call(n, args, st),
            _ => {
                self.found = true;
                st
            }
        }
    }

    /// A block, or one pass of a loop.
    fn body(&mut self, b: &Block, st: State) -> State {
        if self.block != Some(std::ptr::from_ref(b)) {
            return self.list(&b.operators, st);
        }
        let around = self.within;
        self.within = Some(self.loops.len());
        let st = self.list(&b.operators, st);
        self.within = around;
        self.end(st)
    }

    fn list(&mut self, ops: &[Value], st: State) -> State {
        ops.iter().fold(st, |st, op| self.run(op, st))
    }

    /// A call that ends the record, copies the value, writes the reference anew, or has an argument
    /// that does.
    fn call(&mut self, n: &Value, args: &[Value], st: State) -> State {
        let copies = args.iter().any(|a| self.is_copied(a));
        let renewed = self.walk.renews(n, self.h, self.slot);
        let (walk, h) = (self.walk, self.h);
        let written = |i: usize, a: &Value| Some(i) == renewed || copies && walk.own_place(a, h);
        let mut st = st;
        let mut any = st;
        for (i, a) in args.iter().enumerate() {
            if !written(i, a) {
                st = self.run(a, st);
                any |= st;
            }
        }
        // The call reads its arguments when all of them ran.
        for (i, a) in args.iter().enumerate() {
            if !(self.moves(a) || written(i, a)) {
                self.read(a, any);
            }
        }
        if copies {
            // A copy into a part of `h` gives it the references of that part alone.
            let part = args.iter().find(|a| self.walk.own_place(a, self.h));
            if part.is_none_or(|p| self.walk.holds_slot(p, self.h, self.slot)) {
                self.taken | (st & SHARED)
            } else {
                st
            }
        } else if renewed.is_some() {
            st & SHARED
        } else if self.gives(n.unspan()) {
            self.end(st)
        } else {
            st
        }
    }

    fn leave(&mut self, out: u16, how: usize, st: State) -> State {
        let at = self.loops.len().checked_sub(usize::from(out) + 1);
        let leaves = matches!((self.within, at), (Some(around), Some(at)) if at < around);
        let st = if leaves { self.end(st) } else { st };
        if let Some(around) = at.and_then(|at| self.loops.get_mut(at)) {
            around[how] |= st;
        } else {
            self.found = true;
        }
        0
    }

    /// The record ends.
    fn end(&mut self, st: State) -> State {
        self.found |= st & SHARED != 0;
        if st == 0 { 0 } else { ENDED }
    }

    /// `n` ends nothing and copies nothing: what does it use `h` for?
    fn read(&mut self, n: &Value, st: State) -> State {
        if st == 0 || self.walk.keeps_closed(n, self.h, self.slot) {
            return st;
        }
        if let Some((other, rhs)) = self.walk.holder_of(n, self.h) {
            self.found |= st & ENDED != 0 && self.read_through(other, rhs);
            return st;
        }
        self.found |= st & ENDED != 0;
        if self.walk.reads_values(n, self.h, true, None) {
            st
        } else {
            st | SHARED
        }
    }

    /// Is `n` a new value of `c`?
    fn gives(&self, n: &Value) -> bool {
        self.c.is_some() && self.walk.assigns(n) == self.c
    }

    /// `other` got the reference after its record ended: may anything look through that one?
    fn read_through(&mut self, other: u16, copied: &Value) -> bool {
        let from = copied;
        let copied = std::ptr::from_ref(copied);
        if self.followed.contains(&copied) {
            return false;
        }
        if !self.walk.followable(other) {
            return true;
        }
        // The part `other` got may lack the reference.
        let Some(slot) = self.walk.slot_in(from, self.h, self.slot) else {
            return false;
        };
        self.followed.push(copied);
        let mut reads = Reads {
            h: other,
            slot,
            copied,
            taken: ENDED,
            followed: std::mem::take(&mut self.followed),
            loops: Vec::new(),
            within: None,
            found: false,
            ..*self
        };
        reads.run(&self.walk.data.body(self.walk.d_nr).code, 0);
        self.followed = reads.followed;
        reads.found
    }

    fn is_copied(&self, n: &Value) -> bool {
        std::ptr::eq(n, self.copied)
    }

    /// Does something in `n` change what `h` holds, or leave the place it stands in?  The copied
    /// value itself does not: the statement around it is the copy.
    fn moves(&self, n: &Value) -> bool {
        if self.gives(n)
            || matches!(n.unspan(), Value::Set(w, _) if *w == self.h)
            || self.walk.renews(n, self.h, self.slot).is_some()
        {
            return true;
        }
        if matches!(
            n.unspan(),
            Value::Break(_) | Value::Continue(_) | Value::Return(_)
        ) {
            return true;
        }
        let mut found = false;
        n.for_each_child(&mut |k| found = found || self.is_copied(k) || self.moves(k));
        found
    }
}
