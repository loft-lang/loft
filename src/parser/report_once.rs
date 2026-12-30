// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR): a part of src/parser/mod.rs

//! `@FR-E-Report` — an index read out of range writes ONE line, and none where the program
//! guards it.
//!
//! One place a program writes can stand in the tree more than once: a slot of an enum is read for
//! its tag and again for its payload, `v[i].x += 1` names it as target and as operand, and a record
//! written into an element names the element once per field.  Every copy is the same access, so the
//! first one evaluated reports and the others are the silent operator
//! ([`Parser::report_reads_once`]).  A guard owns the null of the whole place, so it silences
//! every copy ([`Parser::silence_guarded`]).

use crate::data::{Data, Value};
use crate::parser::Parser;

/// The silent twin of an operator that reports a fault: it answers the same null and writes no
/// line.  `None` for an operator that has none.
fn silent_twin(data: &Data, op: u32) -> Option<u32> {
    let twin = match data.def(op).name() {
        "OpAddInt" => "OpAddIntNullable",
        "OpMinInt" => "OpMinIntNullable",
        "OpMulInt" => "OpMulIntNullable",
        "OpDivInt" => "OpDivIntNullable",
        "OpRemInt" => "OpRemIntNullable",
        "OpGetVector" => "OpGetVectorNullable",
        "OpVectorRef" => "OpVectorRefNullable",
        "OpTextCharacter" => "OpTextCharacterNullable",
        "OpDivFloat" => "OpDivFloatNullable",
        "OpRemFloat" => "OpRemFloatNullable",
        "OpDivSingle" => "OpDivSingleNullable",
        "OpRemSingle" => "OpRemSingleNullable",
        _ => return None,
    };
    let nr = data.def_nr(twin);
    (nr != u32::MAX).then_some(nr)
}

/// Is `op` a read at an index that reports when the index names nothing?
fn reports_an_index(data: &Data, op: u32) -> bool {
    matches!(
        data.def(op).name(),
        "OpGetVector" | "OpVectorRef" | "OpTextCharacter"
    )
}

/// Is `op` a step from a place to a part of it, or the fetch of the value a place holds — an
/// operator whose null is the null of its first operand?
fn passes_the_null_on(data: &Data, op: u32) -> bool {
    matches!(
        data.def(op).name(),
        "OpGetInt"
            | "OpGetInt4"
            | "OpGetInt4Raw"
            | "OpGetInt4Full"
            | "OpGetByte"
            | "OpGetByteNullable"
            | "OpGetShort"
            | "OpGetShortRaw"
            | "OpGetShortFull"
            | "OpGetShortSpare"
            | "OpGetText"
            | "OpGetSingle"
            | "OpGetFloat"
            | "OpGetEnum"
            | "OpGetBoolean"
            | "OpGetCharacter"
            | "OpGetField"
            | "OpGetDbRef"
            | "OpGetRef"
            | "OpRefFromChildRec"
    )
}

/// Every reporting operator in `node` becomes its silent twin.
pub(super) fn silence_all(data: &Data, node: &mut Value) {
    node.map_nodes(&mut |n| {
        if let Value::Call(op, _) = n
            && let Some(twin) = silent_twin(data, *op)
        {
            *op = twin;
        }
    });
}

/// Which argument of `op` is the place it writes, for an operator that writes one.
fn written_argument(data: &Data, op: u32) -> Option<usize> {
    let name = data.def(op).name();
    if name == "OpCopyRecord" {
        return Some(1);
    }
    [
        "OpSet",
        "OpClear",
        "OpPush",
        "OpAppend",
        "OpNewRecord",
        "OpFinishRecord",
    ]
    .iter()
    .any(|lead| name.starts_with(lead))
    .then_some(0)
}

/// The places a statement has reached for a write, in evaluation order.
struct Seen<'d> {
    data: &'d Data,
    reads: Vec<Value>,
}

impl Seen<'_> {
    /// One node in evaluation order: a read of a place the statement reached before is
    /// silenced.
    fn visit(&mut self, node: &mut Value) {
        match node {
            Value::Span(b) => self.visit(&mut b.1),
            // The statements of a block of the source were each read on their own.
            Value::Block(bl) | Value::Loop(bl)
                if bl.operators.iter().any(|o| matches!(o, Value::Line(_))) =>
            {
                self.reads.clear();
            }
            Value::Call(op, args) => {
                let op = *op;
                if self.reads.iter().any(|r| same_call(r, op, args)) {
                    silence_all(self.data, node);
                    return;
                }
                let target = written_argument(self.data, op);
                for (at, a) in args.iter_mut().enumerate() {
                    let found = if target == Some(at) {
                        self.index_reads(a)
                    } else {
                        Vec::new()
                    };
                    self.visit(a);
                    self.reads.extend(found);
                }
                if !self.data.def(op).name().starts_with("Op") {
                    self.forget_reached_by(args);
                }
            }
            Value::CallRef(_, args) => {
                for a in args {
                    self.visit(a);
                }
                self.reads.clear();
            }
            Value::Set(v, value) => {
                self.visit(value);
                self.reads.retain(|r| !r.reads_var(*v));
            }
            Value::If(test, then, els) => {
                self.visit(test);
                let before = self.reads.clone();
                self.visit(then);
                self.reads.clone_from(&before);
                self.visit(els);
                self.reads = before;
            }
            Value::Loop(_) | Value::Iter(..) | Value::Parallel(_) => {
                self.reads.clear();
                node.for_each_child_mut(&mut |n| self.visit(n));
                self.reads.clear();
            }
            _ => node.for_each_child_mut(&mut |n| self.visit(n)),
        }
    }

    /// The reporting index reads on the way to `place`.
    fn index_reads(&self, place: &Value) -> Vec<Value> {
        let mut found = Vec::new();
        place.walk(&mut |n| {
            if let Value::Call(op, _) = n
                && reports_an_index(self.data, *op)
            {
                found.push(n.clone());
            }
        });
        found
    }

    /// A call may change what its arguments reach, so a read of the same variable after it is
    /// an access of its own.
    fn forget_reached_by(&mut self, args: &[Value]) {
        self.reads.retain(|r| {
            let mut met = false;
            r.walk(&mut |n| {
                if let Value::Var(v) = n {
                    met |= args.iter().any(|a| a.reads_var(*v));
                }
            });
            !met
        });
    }
}

/// The first copy of the silent place `quiet` that `node` evaluates becomes `loud`.  Answers
/// whether one was met on some path; a path that met `loud` itself is served already.
fn give_line(node: &mut Value, quiet: &Value, loud: &Value) -> bool {
    if node == quiet {
        node.clone_from(loud);
        return true;
    }
    if node == loud {
        return true;
    }
    if let Value::If(test, then, els) = node {
        if give_line(test, quiet, loud) {
            return true;
        }
        let first = give_line(then, quiet, loud);
        give_line(els, quiet, loud) || first
    } else {
        let mut met = false;
        node.for_each_child_mut(&mut |n| met = met || give_line(n, quiet, loud));
        met
    }
}

fn same_call(read: &Value, op: u32, args: &[Value]) -> bool {
    matches!(read, Value::Call(o, a) if *o == op && a == args)
}

/// Do `a` and `b` name one place, where one of them may read it silently
/// ([`Parser::report_reads_once`])?  Source positions do not count.  A shape not named here
/// compares by `==`, and unequal means that nothing is proven of the place: a diagnostic too
/// many, never a null read in silence.
#[must_use]
pub(crate) fn same_place(data: &Data, a: &Value, b: &Value) -> bool {
    match (a.unspan(), b.unspan()) {
        (Value::Call(x, xs), Value::Call(y, ys)) => {
            (x == y || silent_twin(data, *x) == Some(*y) || silent_twin(data, *y) == Some(*x))
                && xs.len() == ys.len()
                && xs.iter().zip(ys).all(|(p, q)| same_place(data, p, q))
        }
        // The read of a tagged slot, its tag's read and its payload's.
        (Value::If(test, then, els), Value::If(test_b, then_b, els_b)) => {
            same_place(data, test, test_b)
                && same_place(data, then, then_b)
                && same_place(data, els, els_b)
        }
        (x, y) => x == y,
    }
}

impl Parser {
    /// `@FR-E-Report` — a statement that writes a place reports its absence once: the first copy
    /// of the place that is evaluated reports, each later one is silent.  The copies of a
    /// tagged slot's READ are silenced where they are built ([`silence_all`]), and two reads
    /// the program writes out (`v[i] + v[i]`) are two accesses.
    pub(crate) fn report_reads_once(&self, statement: &mut Value) {
        if self.first_pass || crate::env_once!(std::env::var_os("LOFT_NO_REPORT_ONCE").is_some()) {
            return;
        }
        Seen {
            data: &self.data,
            reads: Vec::new(),
        }
        .visit(statement);
    }

    /// `@FR-E-Report` — the match `code` read its subject `place` silently wherever it names it:
    /// the first of those reads that a path evaluates reports, unless a `null` arm `guards` it.
    pub(crate) fn first_read_reports(&self, code: &mut Value, mut place: Value, guarded: bool) {
        let mut quiet = place.unspan().clone();
        silence_all(&self.data, &mut quiet);
        if guarded {
            Self::silence_guarded(&mut place, &self.data);
        }
        if quiet != *place.unspan() {
            give_line(code, &quiet, place.unspan());
        }
    }

    /// `@FR-E-Report` — `code` is GUARDED: something reads the null it answers, so the fault
    /// that makes it writes no line.  Silenced are the operator that computes the value and every
    /// index read on the way to the place it is fetched from (`v[i].a[j] ?? d`), in each copy
    /// the tree holds of it.  An operand that is a value of its own — the index, a call's
    /// argument — is not the guarded null and keeps its report.
    pub(crate) fn silence_guarded(code: &mut Value, data: &Data) {
        match code.unspan_mut() {
            Value::Call(op, args) => {
                let index = reports_an_index(data, *op);
                if let Some(twin) = silent_twin(data, *op) {
                    *op = twin;
                    if !index {
                        return;
                    }
                }
                let boolean = data.def(*op).name() == "OpEqInt"
                    && matches!(args.first().map(Value::unspan), Some(Value::Call(d, _))
                        if data.def(*d).name() == "OpGetByte");
                let onward = index
                    || boolean
                    || passes_the_null_on(data, *op)
                    || matches!(
                        data.def(*op).name(),
                        "OpGetVectorNullable" | "OpVectorRefNullable"
                    );
                if onward && let Some(place) = args.first_mut() {
                    Self::silence_guarded(place, data);
                }
            }
            // The read of a tagged slot (`nullable_pick`, `read_through_enum_slot`): the tag
            // and the payload are two reads of the one place.
            Value::If(test, then, els) => {
                let reads_slot = |v: &Value| {
                    matches!(v.unspan(), Value::Call(d, a)
                        if a.is_empty() && data.def(*d).name() == "OpNullRefSentinel")
                };
                let payload = if reads_slot(els) {
                    then
                } else if reads_slot(then) {
                    els
                } else {
                    return;
                };
                Self::silence_guarded(payload, data);
                Self::silence_tag_test(test, data);
            }
            Value::Block(bl)
                if matches!(
                    bl.name,
                    "tuple_unbox" | "nullable_slot_read" | "enum_slot_read_named"
                ) =>
            {
                if let Some(Value::Set(_, place)) = bl.operators.first_mut().map(Value::unspan_mut)
                {
                    Self::silence_guarded(place, data);
                }
            }
            _ => {}
        }
    }

    /// The place a slot's absence test reads, silenced with the slot
    /// ([`Self::silence_guarded`]).
    pub(crate) fn silence_tag_test(test: &mut Value, data: &Data) {
        match test.unspan_mut() {
            Value::Call(op, args) => match data.def(*op).name() {
                "OpNot" | "OpEqInt" | "OpConvIntFromEnum" => {
                    if let Some(a) = args.first_mut() {
                        Self::silence_tag_test(a, data);
                    }
                }
                // The test of a slot whose place is read once (`Parser::null_test`).
                "OpConvBoolFromInt" | "OpDivIntNullable" => {
                    if let Some(a) = args.last_mut() {
                        Self::silence_tag_test(a, data);
                    }
                }
                "OpRefIsNull" | "OpVectorIsNull" | "OpGetInt4" | "OpGetEnum"
                | "OpConvBoolFromRef" => {
                    if let Some(a) = args.first_mut() {
                        Self::silence_guarded(a, data);
                    }
                }
                _ => {}
            },
            Value::If(a, b, c) => {
                Self::silence_tag_test(a, data);
                Self::silence_tag_test(b, data);
                Self::silence_tag_test(c, data);
            }
            _ => {}
        }
    }

    /// `@FR-H-Write-Else` — a store's `else` arm owns the failure: every read of the `target`
    /// place among the statement's steps is silent.
    pub(crate) fn silence_target(&self, target: &Value, steps: &mut [Value]) {
        let mut places: Vec<Value> = Vec::new();
        target.walk(&mut |n| {
            if let Value::Call(op, _) = n
                && reports_an_index(&self.data, *op)
            {
                places.push(n.clone());
            }
        });
        for s in steps {
            s.map_nodes(&mut |n| {
                if let Value::Call(op, args) = n
                    && places.iter().any(|p| same_call(p, *op, args))
                    && let Some(twin) = silent_twin(&self.data, *op)
                {
                    *op = twin;
                }
            });
        }
    }
}
