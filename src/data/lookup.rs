// Copyright (c) 2022 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I62 — IR data model, finding a definition

//! From a name, a type or an operator to its definition number, and from a definition to its
//! callers, children and variants.

use super::{
    Argument, Body, Data, DefType, Definition, Deps, LateText, MAIN_SOURCE, Position, STD_SOURCE,
    Type, Value, builtin_type_alias, made_key,
};
use crate::lexer::Lexer;
use crate::variables::Function;
use std::collections::HashMap;

/// Plan-06 phase 5b' (DESIGN.md D12) — recursive walk of a `Value`
/// tree collecting every `Value::Call(callee, _)` edge.  Pushes
/// `(callee, caller_d_nr)` pairs onto `edges`.
///
/// Skips `Value::CallRef` (runtime function reference) — phase 5e
/// pessimises CallRef-routed callers because the actual callee is
/// not statically known.
#[allow(clippy::similar_names)]
fn collect_callees(value: &Value, caller: u32, edges: &mut Vec<(u32, u32)>) {
    match value {
        Value::Call(callee, args) => {
            edges.push((*callee, caller));
            for a in args {
                collect_callees(a, caller, edges);
            }
        }
        Value::CallRef(_, args) => {
            // The actual callee is a runtime value; skip the edge,
            // but still walk arg expressions for nested Call edges.
            for a in args {
                collect_callees(a, caller, edges);
            }
        }
        Value::Block(b) => {
            for v in &b.operators {
                collect_callees(v, caller, edges);
            }
        }
        Value::Insert(vs) => {
            for v in vs {
                collect_callees(v, caller, edges);
            }
        }
        Value::If(c, t, e) => {
            collect_callees(c, caller, edges);
            collect_callees(t, caller, edges);
            collect_callees(e, caller, edges);
        }
        Value::Loop(body) => {
            for v in &body.operators {
                collect_callees(v, caller, edges);
            }
        }
        Value::Set(_, rhs) => {
            collect_callees(rhs, caller, edges);
        }
        // Every OTHER node descends via the keystone rather than being treated as a leaf.
        //
        // This arm used to be `_ => {}`, with a comment saying a missed variant would surface
        // as a "callers_of returns empty" regression because the phase-5e tests covered it.
        // They did not: the only recursion test builds a `Value::If`, and the arms above never
        // included `Return`, `Drop` or `Span` — which are not future variants, they are the
        // ones a body uses every day.  So `fn f() { return g(); }` recorded NO edge from `f`
        // to `g`, and the caller index simply did not know about it.
        //
        // Descending through the keystone means a variant nobody thought of cannot silently
        // become a leaf, which is the property the old comment claimed and did not have.
        other => {
            other.for_each_child(&mut |c| collect_callees(c, caller, edges));
        }
    }
}

impl Data {
    /// The name to LINK for a `#native "sym"` binding — `sym` itself unless the
    /// owning library implements it under another name (loft#907).
    ///
    /// `#native "sym"` is an API id, not a promise about the Rust fn behind it: a
    /// library registers its implementations by loft symbol
    /// (`loft_register_bridges! { "sym" => other_fn__loft_bridge }`) and may point
    /// one at a differently-named fn.  The interpreter follows that table; native
    /// codegen has to be told the same answer, or it links whatever else the cdylib
    /// exports under `sym` and marshals the call into it — silently, since a C-ABI
    /// link matches on name alone.  [`native_impl_symbols`](Self::native_impl_symbols)
    /// holds only the entries where the two names differ, so the ordinary binding
    /// borrows straight through.
    #[must_use]
    pub fn link_symbol<'s>(&'s self, sym: &'s str) -> &'s str {
        self.native_impl_symbols
            .get(sym)
            .map_or(sym, String::as_str)
    }

    /// Get the corresponding number from a definition on name.
    /// This will test both the own source file or the standard library data.
    /// @FR-F-Test (C23-R10) — the functions a program without `main` runs, the same on every
    /// backend (C23-D1): the program's own zero-parameter functions, narrowed to its tests
    /// ([`Self::narrow_to_tests`]).  A `#native` import has no loft body, and an iterator
    /// is a generator, not a run.
    #[must_use]
    pub fn program_tests(&self) -> Vec<u32> {
        let mut fns: Vec<u32> = (0..self.definitions())
            .filter(|&d| {
                let def = self.def(d);
                matches!(def.def_type, DefType::Function)
                    && def.source == MAIN_SOURCE
                    && def.name.starts_with("n_")
                    && !def.is_compiler_written_fn()
                    && def.native.is_empty()
                    && def.attributes.is_empty()
                    && !matches!(def.returned.base(), Type::Iterator(..))
            })
            .collect();
        self.narrow_to_tests(&mut fns);
        fns
    }

    /// @FR-F-Test (C23-R10) — of a file's runnable functions, the tests: the ones marked
    /// `#test` when it marks any.  A name means nothing: a file that marks none keeps every
    /// function — a script run through its functions.
    pub fn narrow_to_tests(&self, fns: &mut Vec<u32>) {
        if fns.iter().any(|&d| self.def(d).test_mark) {
            fns.retain(|&d| self.def(d).test_mark);
        }
    }

    #[must_use]
    #[track_caller]
    pub fn def_nr(&self, name: &str) -> u32 {
        self.def_nr_in(self.source, name)
    }

    /// `name` as the file that declares definition `d` sees it.  A step that runs over every
    /// file at once asks this: the parser then stands in the program's own file, where a name of
    /// a used file is not known, and [`Self::def_nr`] finds nothing or another definition.
    #[must_use]
    #[track_caller]
    pub fn def_nr_seen_by(&self, d: u32, name: &str) -> u32 {
        self.def_nr_in(self.definitions[d as usize].source, name)
    }

    #[track_caller]
    fn def_nr_in(&self, source: u16, name: &str) -> u32 {
        let d = self.def_names.get_or_std(name, source).unwrap_or(u32::MAX);
        if d == u32::MAX {
            return self.crossed(name, true);
        }
        // `@FR-F-Std` — a struct or enum the stdlib keeps without `pub` is in no program's
        // namespace, and nothing is lowered to it by its name: the compiler asks the stdlib's
        // own names for it ([`Self::source_nr`]).
        if source != STD_SOURCE && self.is_std_private_type(name) {
            return self.source_nr(source, name);
        }
        // `@FR-F-Std` (C23-R6) — a stdlib item that is not `pub` is the compiler's: a program
        // or library may define the same name for itself ([`Self::written_nr`] reaches that),
        // and the compiler's lookup still answers the stdlib's.
        if d != u32::MAX
            && self.definitions[d as usize].source != STD_SOURCE
            && let Some(s) = self.def_names.get(name, STD_SOURCE)
            && !self.definitions[s as usize].pub_visible
        {
            return s;
        }
        d
    }

    /// C23-R7 — the definition the compiler made under `name` ([`Self::add_made`]): its
    /// lambdas, their closure records, a parameter default's function.  A program's definition
    /// of the same name is [`Self::def_nr`]'s, never this one's.
    #[must_use]
    #[track_caller]
    pub fn made_nr(&self, name: &str) -> u32 {
        match self
            .def_names
            .get_or_std(&made_key(name, true), self.source)
        {
            Some(d) => d,
            None => self.crossed(name, false),
        }
    }

    /// Install `function` as the body of definition `d`, carrying `d`'s kind
    /// ([`Function::made_def`]) and file ([`Function::def_source`]), so [`Self::fn_def_nr`] finds `d` again from the body alone.
    pub fn set_body(&mut self, d: u32, mut function: Function) {
        function.made_def = self.definitions[d as usize].made;
        function.def_source = self.definitions[d as usize].source;
        self.bodies[d as usize].variables = function;
    }

    /// C23-R7 — the definition `function` is the body of, found by its kind in the file that
    /// declares it, whichever file is active.  A table that names no file, or whose name is not
    /// its definition's (an instance carries its template's), is looked up from the active file.
    /// `LOFT_NO_FRAME_FILE=1` looks every one up from there.
    #[must_use]
    #[track_caller]
    pub fn fn_def_nr(&self, function: &Function) -> u32 {
        if function.def_source != u16::MAX
            && !crate::env_once!(std::env::var_os("LOFT_NO_FRAME_FILE").is_some())
        {
            let key = made_key(&function.name, function.made_def);
            if let Some(d) = self.def_names.get(&key, function.def_source) {
                return d;
            }
        }
        self.fn_def_nr_in_use(function)
    }

    /// The definition `function`'s name finds from the active file: none for a function of a file
    /// that is used under its own name.
    #[must_use]
    #[track_caller]
    pub fn fn_def_nr_in_use(&self, function: &Function) -> u32 {
        if function.made_def {
            self.made_nr(&function.name)
        } else {
            self.def_nr(&function.name)
        }
    }

    /// C23-R7 — a lookup of one kind that missed: none, and under `LOFT_NAME_KIND=1` a report
    /// with the site that asked when the other kind's table holds `name` (a site asking for the
    /// wrong kind misses its definition).
    #[track_caller]
    fn crossed(&self, name: &str, written: bool) -> u32 {
        // A miss is common (a name probed before it is declared), so the other table is read
        // only when the report is on: its key costs an allocation.
        if !crate::variables::name_kind_check() {
            return u32::MAX;
        }
        let other = self
            .def_names
            .get_or_std(&made_key(name, written), self.source)
            .unwrap_or(u32::MAX);
        if other != u32::MAX {
            eprintln!(
                "[name-kind] definition `{name}` asked as {} found {} at {}",
                if written { "written" } else { "made" },
                if written { "made" } else { "written" },
                std::panic::Location::caller()
            );
        }
        u32::MAX
    }

    /// C23-R7 — [`Self::add_def`] for a definition the compiler makes: [`Self::made_nr`] finds
    /// it and [`Self::def_nr`] does not, so a program may define the same name for itself.
    pub fn add_made_def(&mut self, name: &str, position: &Position, def_type: DefType) -> u32 {
        let outer = std::mem::replace(&mut self.minting_made, true);
        let d = self.add_def(name, position, def_type);
        self.minting_made = outer;
        d
    }

    /// C23-R7 — [`Self::add_fn`] for a function the compiler makes (a lambda, a parameter
    /// default's function, a `par` worker), as [`Self::add_made_def`].
    pub fn add_made_fn(&mut self, lexer: &mut Lexer, fn_name: &str, arguments: &[Argument]) -> u32 {
        let outer = std::mem::replace(&mut self.minting_made, true);
        let d = self.add_fn(lexer, fn_name, arguments);
        self.minting_made = outer;
        d
    }

    /// Make source `home` the one that declares made definition `d`.
    pub(crate) fn declare_in(&mut self, d: u32, home: u16) {
        let def = &mut self.definitions[d as usize];
        let key = made_key(&def.name, def.made);
        def.source = home;
        self.def_names.insert(&key, home, d);
    }

    /// Is `name` a struct or an enum the stdlib declares without `pub`?  One the compiler made
    /// (`main_vector<T>`) has a name that no declaration can give.
    fn is_std_private_type(&self, name: &str) -> bool {
        name.bytes().all(|c| c.is_ascii_alphanumeric())
            && self.def_names.get(name, STD_SOURCE).is_some_and(|d| {
                let def = &self.definitions[d as usize];
                !def.pub_visible && matches!(def.def_type, DefType::Struct | DefType::Enum)
            })
    }

    /// `@FR-F-Std` (C23-R6) — the definition a name a PROGRAM wrote reaches: the current
    /// source's own first, then the standard library's only when it is `pub`.  The stdlib's
    /// private items (its operator functions, the targets the compiler lowers to) are not in a
    /// program's namespace, so a program's own definition of such a name is what it calls,
    /// and with none the name is unknown.  [`Self::def_nr`] stays the compiler's lookup.
    #[must_use]
    pub fn written_nr(&self, name: &str) -> u32 {
        if self.source == STD_SOURCE {
            return self.def_nr(name);
        }
        if let Some(own) = self.def_names.get(name, self.source) {
            return own;
        }
        match self.def_names.get(name, STD_SOURCE) {
            Some(s) if self.definitions[s as usize].pub_visible => s,
            _ => u32::MAX,
        }
    }

    /// `@FR-F-Std` — the function `name` a program is entered by: a test, `main`, a breakpoint, a
    /// call from the host.  The name is the program's, so its own function answers it, also beside
    /// a stdlib one of that name that is not `pub`.
    #[must_use]
    pub fn entry_nr(&self, name: &str) -> u32 {
        let key = format!("n_{name}");
        match self.written_nr(&key) {
            u32::MAX => self.def_nr(&key),
            own => own,
        }
    }

    /// `@FR-F-Std` — `d` as a name a program wrote may reach it: `d` itself, or — when `d` is
    /// a stdlib item that is not `pub` — the current source's own definition of `key`.
    #[must_use]
    pub fn written_or_own(&self, d: u32, key: &str) -> u32 {
        if d == u32::MAX
            || self.source == STD_SOURCE
            || self.definitions[d as usize].source != STD_SOURCE
            || self.definitions[d as usize].pub_visible
        {
            return d;
        }
        self.def_names.get(key, self.source).unwrap_or(u32::MAX)
    }

    /// The definition keyed `name` in ANY source, the first one made — for a key that names one
    /// thing program-wide whichever source mints it: an instance of a generic (`@FR-G-Mono`).
    #[must_use]
    pub fn any_source_nr(&self, name: &str) -> u32 {
        self.def_names.first_bound(name).unwrap_or(u32::MAX)
    }

    #[must_use]
    pub fn source_nr(&self, source: u16, name: &str) -> u32 {
        if source == u16::MAX {
            return self.def_nr(name);
        }
        self.def_names.get(name, source).unwrap_or(u32::MAX)
    }

    /// The type an owned vector local of element `elm` is minted as, `main_vector<elm>`: what
    /// the bytecode writer's `OpDatabase` names for it, and every other writer with it.
    #[must_use]
    pub fn owned_vector_type(&self, elm: &Type, source: u16) -> u16 {
        self.name_type(&self.vector_wrapper_name(elm), source)
    }

    /// Is definition `d` a type a value can have — a struct, an enum or one of its variants,
    /// or a named type — and so a type a vector wrapper can be made for?
    fn is_type_def(&self, d: u32) -> bool {
        self.definitions.get(d as usize).is_some_and(|def| {
            matches!(
                def.def_type,
                DefType::Struct | DefType::Enum | DefType::EnumValue | DefType::Type
            )
        })
    }

    /// The name of the record that wraps a vector of `elm` in a store of its own,
    /// `main_vector<elm>` — the one spelling every site that mints, finds or compares such a
    /// wrapper uses.  The wrapper is global (source 0) and found by name, while a type's name
    /// is not unique: a program may declare a `File` beside the standard library's.  So the
    /// first definition of a name (the standard library's, which is parsed first) keeps the
    /// plain wrapper, and each type inside `elm` whose name was first bound to another TYPE adds
    /// `#<its identity>` ([`Data::declared_identity`], a variant's enum before it): never a
    /// definition's number, which follows what else the program holds (`@FR-F-Order`).  A
    /// constant or a function of that name owns no wrapper: the library's constant `E` leaves a
    /// program's `struct E` its plain one.
    #[must_use]
    pub fn vector_wrapper_name(&self, elm: &Type) -> String {
        self.told_apart(format!("main_vector<{}>", elm.name(self)), elm)
    }

    /// The name of the slot of a function value of type `tp` ([`crate::database::Stores::function`]):
    /// the type as it is written, told apart from one that names another type of the same name
    /// as a vector's wrapper is.
    #[must_use]
    pub fn function_slot_name(&self, tp: &Type) -> String {
        self.told_apart(tp.name(self), tp)
    }

    /// `name`, the schema key of `elm`, with the identity of each type in it that is not the
    /// first of its name ([`Self::vector_wrapper_name`]).
    fn told_apart(&self, mut name: String, elm: &Type) -> String {
        // Each definition once, in the order the walk meets it: peeled through `base()` (a
        // nullable element names the same type, @FR-N-Shape), an `Optional` node and the node
        // inside it are the same definition.
        let mut seen: Vec<u32> = Vec::new();
        elm.any_node(&mut |t| {
            if let Type::Enum(d, _, _)
            | Type::Reference(d, _)
            | Type::Sorted(d, _, _)
            | Type::Index(d, _, _)
            | Type::Radix(d, _, _)
            | Type::Trie(d, _, _)
            | Type::Hash(d, _, _) = t.base()
                && !seen.contains(d)
                && (*d as usize) < self.definitions.len()
                && self
                    .def_names
                    .first_bound(&self.definitions[*d as usize].name)
                    // A generic's type-variable placeholder is no earlier type: its wrapper is
                    // spelled `__typevar_<T>` already, so a user's `T` keeps the bare one.
                    .is_some_and(|first| {
                        first != *d
                            && self.is_type_def(first)
                            && !self.is_type_var_placeholder(first)
                    })
            {
                seen.push(*d);
                let _ = {
                    use std::fmt::Write as _;
                    let def = &self.definitions[*d as usize];
                    let owner = match self.definitions.get(def.parent as usize) {
                        Some(e) if def.def_type == DefType::EnumValue => format!("{}::", e.name),
                        _ => String::new(),
                    };
                    write!(name, "#{owner}{}", self.declared_identity(*d))
                };
            }
            false
        });
        name
    }

    /** Get the definition by name
    # Panics
    When an unknown definition is requested
    */
    #[must_use]
    pub fn name_type(&self, name: &str, source: u16) -> u16 {
        let nr = if let Some(nr) = self.def_names.get_or_std(name, source) {
            nr
        } else {
            return u16::MAX;
        };
        self.definitions[nr as usize].known_type
    }

    /** Get the definition by name from a given source file
    # Panics
    When an unknown definition is requested
    */
    #[must_use]
    pub fn source_name(&self, source: u16, name: &str) -> &Definition {
        let Some(nr) = self.def_names.get(name, source) else {
            panic!("Unknown definition {name}");
        };
        &self.definitions[nr as usize]
    }

    /// Which arguments of each operator carry a database type row, read off the operator's
    /// declaration: a parameter named `tp` or `*_tp`, the source `dispatch_call` fills them
    /// from.  `OpCopyRecord`'s also carries flag bits beside the row
    /// ([`crate::keys::COPY_TP_MASK`]).  A row in the IR is a plain `Int`, so a pass that
    /// renumbers types (a monomorph, a header) finds the rows here.
    #[must_use]
    pub fn type_row_args(&self) -> std::collections::HashMap<u32, Vec<usize>> {
        let mut rows = std::collections::HashMap::new();
        for (i, def) in self.definitions.iter().enumerate() {
            if !def.name.starts_with("Op") {
                continue;
            }
            let at: Vec<usize> = def
                .attributes()
                .iter()
                .enumerate()
                .filter(|(_, a)| a.name == "tp" || a.name.ends_with("_tp"))
                .map(|(k, _)| k)
                .collect();
            if !at.is_empty() {
                rows.insert(i as u32, at);
            }
        }
        rows
    }

    /// Is the type row the operator `d` carries that of a list's ELEMENT, and not of a record?
    #[must_use]
    pub(crate) fn names_element_row(&self, d: u32) -> bool {
        let name = self.def(d).name();
        name.contains("Vec") || name == "OpKeepRange" || name == "OpRemove"
    }

    /// Per function whose call names a definition by an integer operand, that operand: the
    /// constant `OpConstRef` reads and the worker a `par` loop's runtime entry starts.
    #[must_use]
    pub fn def_number_args(&self) -> std::collections::HashMap<u32, usize> {
        let mut at = std::collections::HashMap::new();
        for (i, def) in self.definitions.iter().enumerate() {
            if def.name == "OpConstRef" {
                at.insert(i as u32, 0);
            } else if def.name.starts_with("n_parallel_")
                && def.is_stdlib()
                && let Some(k) = def
                    .attributes()
                    .iter()
                    .position(|a| a.name == "func" || a.name == "fold")
            {
                at.insert(i as u32, k);
            }
        }
        at
    }

    /// @FR-F-Surface — a `pub` item, or a forward-reference stub.  A stub is not an item and
    /// has no `pub` of its own: it travels with the import so the importer's declaration can
    /// adopt it (loft#801), and that declaration decides whether it is `pub`.  Its USER's
    /// `pub` decided the trip before, so a private function naming the importer's type
    /// above its declaration was refused where a `pub` one compiled.
    /// @PLN249 B5 — is `d` a function whose body is loft code: no `#rust` template, and its
    /// code here or, placed from a header, in its own file.  What a CALLER asks of a callee
    /// (`@FR-R-WorkBuffer`'s result clause, `loft_callee_admits`): it answers the same whether
    /// the callee was parsed or placed.  A pass that rewrites `d`'s own body asks whether
    /// the code is here instead.
    /// Is callee `d` NATIVE to a caller that asks what it does: no code here, and no loft body
    /// placed from a header (`@PLN249`).  A write analysis reads a native as one that may
    /// write every argument; a placed function says what it writes in its header instead
    /// (`use_analysis::callee_written_params`).
    #[must_use]
    pub fn is_native_callee(&self, d: u32) -> bool {
        *self.body(d).code() == Value::Null
            && !self.bodied_elsewhere.contains(&d)
            && !self.bodied_ahead.contains(&d)
    }

    /// [`Definition::is_loft_defined`] asked by a CALLER: a function placed from a header with a
    /// loft body answers as it does parsed (`@PLN249`).  Its code is not here, so a pass that
    /// walks the callee's body still asks the definition itself.
    #[must_use]
    pub fn loft_defined(&self, d: u32) -> bool {
        self.def(d).is_loft_defined(self.body(d))
            || self.bodied_elsewhere.contains(&d)
            || (self.bodied_ahead.contains(&d) && self.def(d).loft_named())
    }

    /// A placed function's parameter fact of `kind` ([`PARAMS_REASSIGNS`], …) as a vector of
    /// `n` flags, `None` when `d` is not placed.
    #[must_use]
    pub fn placed_params(&self, d: u32, kind: u8, n: usize) -> Option<Vec<bool>> {
        if !self.bodied_elsewhere.contains(&d) {
            return None;
        }
        let set = self.params_elsewhere.get(&(d, kind));
        Some(
            (0..n)
                .map(|i| set.is_some_and(|s| s.contains(&(i as u16))))
                .collect(),
        )
    }

    /// Take the late text buffer `late` off the declaration of `d`, a function placed from its
    /// header: the second pass of the whole build read `d`'s callers before `d` had it, and a
    /// file built alone reads them as that pass did ([`Self::give_late_text`]).
    pub fn withhold_late_text(&mut self, d: u32, late: LateText) {
        let k = usize::from(late.attr);
        let def = &mut self.definitions[d as usize];
        if k >= def.attributes.len() || self.withheld_text.contains_key(&d) {
            return;
        }
        let buffer = def.attributes.remove(k);
        def.attr_names.remove(&buffer.name);
        for at in def.attr_names.values_mut().filter(|at| **at > k) {
            *at -= 1;
        }
        let plain = def
            .returned
            .clone()
            .rewrap_deps(&Deps::attrs(late.borrows.clone()));
        let full = std::mem::replace(&mut def.returned, plain);
        self.withheld_text.insert(d, (buffer, full));
        self.late_text.insert(d, late);
    }

    /// Give each placed function that got its text buffer in `round` that buffer back, and
    /// answer them, in the order of their numbers.
    pub fn give_late_text(&mut self, round: u16) -> Vec<u32> {
        let mut due: Vec<u32> = self
            .withheld_text
            .keys()
            .copied()
            .filter(|d| self.late_text[d].round <= round)
            .collect();
        due.sort_unstable();
        for &d in &due {
            let k = usize::from(self.late_text[&d].attr);
            if let Some((buffer, full)) = self.withheld_text.remove(&d) {
                let def = &mut self.definitions[d as usize];
                for at in def.attr_names.values_mut().filter(|at| **at >= k) {
                    *at += 1;
                }
                def.attr_names.insert(buffer.name.clone(), k);
                def.attributes.insert(k, buffer);
                def.returned = full;
            }
        }
        due
    }

    /// @PLN253 — the bodies are swept and none is walked for good yet: what each function's
    /// return borrows now is what a caller on the sweep read, and what one on the final walk
    /// reads of a function walked after it.
    pub fn note_swept_borrows(&mut self) {
        for d in 0..self.definitions() {
            if self.def(d).def_type() == DefType::Function && !self.bodied_elsewhere.contains(&d) {
                let borrows = self.def(d).returned().depend();
                self.swept_borrows.insert(d, borrows);
            }
        }
    }

    /// Does function `d` have a loft body — here, or in the unit of the file a header placed it
    /// from?  A body is any code: a rewrite can root it in a sequence (`Value::Insert`) as well
    /// as a block, and such a function is no less a loft function to its callers.
    #[must_use]
    pub fn has_loft_body(&self, d: u32) -> bool {
        let def = self.def(d);
        let def_body = self.body(d);
        def.def_type() == DefType::Function
            && def.rust().is_empty()
            && (*def_body.code() != Value::Null
                || self.bodied_elsewhere.contains(&d)
                || self.bodied_ahead.contains(&d))
    }

    pub(crate) fn passes_on(&self, d_nr: u32) -> bool {
        let d = &self.definitions[d_nr as usize];
        d.pub_visible || matches!(d.def_type, DefType::Unknown) || self.is_name_only(d_nr)
    }

    /// @PLN187 (@C140, @FR-F-Visible) — is `d_nr` a NAME-ONLY type: not `pub`, but named by a `pub` signature
    /// (or a visible `pub` field) of its own file?  Outside that file it can be named, passed
    /// and stored, never built — [`crate::api_surface::name_only_defs`] is the closure.
    #[must_use]
    pub fn is_name_only(&self, d_nr: u32) -> bool {
        let n = self.definitions();
        let mut cache = self
            .name_only
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let set = match &*cache {
            Some((at, set)) if *at == n => std::sync::Arc::clone(set),
            _ => {
                let set = std::sync::Arc::new(crate::api_surface::name_only_defs(self));
                *cache = Some((n, std::sync::Arc::clone(&set)));
                set
            }
        };
        drop(cache);
        set.contains(&d_nr)
    }

    /// Rewrite every `Type::Unknown(stub_nr)` occurrence in any definition's
    /// `returned` type or attribute typedefs to the resolved type from
    /// `target_def_nr`.  Walks compound types (`Vector`, `RefVar`, `Iterator`,
    /// `Tuple`, `Function`, `Rewritten`) recursively.
    ///
    /// Used by the package-mode driver's Phase C after imports have been
    /// propagated: stub def_nrs created during Phase B's deferred parsing
    /// become resolvable once the real definition is reachable via
    /// `def_names`, and this helper patches every `Type::Unknown(stub_nr)`
    /// pointer to the real type.  Direct mutation of the stored type bypasses
    /// `set_attr_type`'s panic guard, which only accepts replacement when the
    /// outer type is already `Unknown` — we need to patch `Vector<Unknown>`,
    /// `RefVar<Unknown>`, etc., where the outer wrapper is not `Unknown`.
    pub fn rewrite_unknown_refs(&mut self, stub_nr: u32, target_def_nr: u32) {
        let target_type = self.named_type(target_def_nr);
        for d_nr in 0..self.definitions.len() {
            if let Some(new_ret) =
                Self::rewrite_type_opt(&self.definitions[d_nr].returned, stub_nr, &target_type)
            {
                self.definitions[d_nr].returned = new_ret;
            }
            for attr in &mut self.definitions[d_nr].attributes {
                if let Some(new_ty) = Self::rewrite_type_opt(&attr.typedef, stub_nr, &target_type) {
                    attr.typedef = new_ty;
                }
            }
        }
    }

    /// `@FR-F-Order` — the type a declaration's NAME stands for where a type is written, as
    /// `parse_type` reads it once the name is declared.  For every definition that is its
    /// `returned`, except a record variant: its name is the variant's own record
    /// (`self: Circle`), while its `returned` is the enum it belongs to.  A stub resolved
    /// through `returned` gave a method on a variant declared above its enum the enum as its
    /// receiver, and the enum built no dispatcher for it.
    #[must_use]
    pub fn named_type(&self, d_nr: u32) -> Type {
        let d = &self.definitions[d_nr as usize];
        if d.def_type == DefType::EnumValue && matches!(d.returned.base(), Type::Enum(_, true, _)) {
            Type::Reference(d_nr, Deps::none())
        } else {
            d.returned.clone()
        }
    }

    /// Recursive helper for [`rewrite_unknown_refs`].  Returns
    /// `Some(new_type)` when the subtree contained `Type::Unknown(stub)`
    /// and was rewritten, or `None` when the subtree is unchanged.
    #[allow(clippy::only_used_in_recursion)] // kept as associated fn for clarity
    pub(crate) fn rewrite_type_opt(t: &Type, stub: u32, target: &Type) -> Option<Type> {
        match t {
            Type::Unknown(n) if *n == stub => Some(target.clone()),
            Type::Vector(inner, deps) => Self::rewrite_type_opt(inner, stub, target)
                .map(|new_inner| Type::Vector(Box::new(new_inner), deps.clone())),
            Type::RefVar(inner) => Self::rewrite_type_opt(inner, stub, target)
                .map(|new_inner| Type::RefVar(Box::new(new_inner))),
            Type::Rewritten(inner) => Self::rewrite_type_opt(inner, stub, target)
                .map(|new_inner| Type::Rewritten(Box::new(new_inner))),
            // A `?` on the field is a wrapper like any other, and it is the wrapper a
            // forward-referenced field is most likely to be wearing.  Leaving it out left
            // `Optional(Unknown(stub))` in place after every other spelling resolved, so a
            // `Roofs?` field failed with the internal type name (`optional(unknown(700))`)
            // where a plain `Roofs` field succeeded (loft#797).
            // Through the idempotent former: the target a stub resolves to can itself be
            // nullable (`type Maybe = integer?` behind a `Maybe?` field), and a bare re-wrap built
            // `integer??`, which `@FR-N-Idem` says cannot exist (@PLN153 phase 0).
            Type::Optional(inner) => {
                Self::rewrite_type_opt(inner, stub, target).map(Type::optional)
            }
            Type::Iterator(step, internal, keeps) => {
                let new_step = Self::rewrite_type_opt(step, stub, target);
                let new_internal = Self::rewrite_type_opt(internal, stub, target);
                if new_step.is_none() && new_internal.is_none() {
                    None
                } else {
                    Some(Type::Iterator(
                        Box::new(new_step.unwrap_or_else(|| (**step).clone())),
                        Box::new(new_internal.unwrap_or_else(|| (**internal).clone())),
                        *keeps,
                    ))
                }
            }
            Type::Tuple(elems) => {
                let mut changed = false;
                let new_elems: Vec<Type> = elems
                    .iter()
                    .map(|e| match Self::rewrite_type_opt(e, stub, target) {
                        Some(new_e) => {
                            changed = true;
                            new_e
                        }
                        None => e.clone(),
                    })
                    .collect();
                if changed {
                    Some(Type::Tuple(new_elems))
                } else {
                    None
                }
            }
            Type::Function(args, ret, deps, consts) => {
                let mut changed = false;
                let new_args: Vec<Type> = args
                    .iter()
                    .map(|a| match Self::rewrite_type_opt(a, stub, target) {
                        Some(new_a) => {
                            changed = true;
                            new_a
                        }
                        None => a.clone(),
                    })
                    .collect();
                let new_ret_opt = Self::rewrite_type_opt(ret, stub, target);
                if changed || new_ret_opt.is_some() {
                    Some(Type::Function(
                        new_args,
                        Box::new(new_ret_opt.unwrap_or_else(|| (**ret).clone())),
                        deps.clone(),
                        *consts,
                    ))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /** Get a definition.
    # Panics
    When no definition on that number is found
    */
    #[must_use]
    pub fn def(&self, dnr: u32) -> &Definition {
        assert_ne!(dnr, u32::MAX, "Unknown definition");
        &self.definitions[dnr as usize]
    }

    /// The IR of definition `dnr`.
    ///
    /// # Panics
    /// When there is no such definition, or its body is gone.
    #[must_use]
    #[track_caller]
    pub fn body(&self, dnr: u32) -> &Body {
        assert_ne!(dnr, u32::MAX, "Unknown definition");
        &self.bodies[dnr as usize]
    }

    /// Plan-07 phase 5 suggestions.  Find a similar type name —
    /// struct, enum, or enum-value — across all loaded definitions.
    /// Skips synthetic compiler-generated types (`__tuple<…>`,
    /// `__fn_ref`, `Self`, etc.) and single-character names (which
    /// are almost always interface generic-type parameters like
    /// `T` / `K` / `V` and would mis-suggest in user code).
    ///
    /// Free function on `Data` so both `Parser::suggest_type_name`
    /// and `typedef::actual_types`'s "Undefined type" emitter can
    /// reach it without threading the parser through.
    #[must_use]
    pub fn suggest_type_name(&self, name: &str) -> Option<String> {
        // A name a newcomer types out of habit from another language resolves by
        // TABLE, not by edit distance — `int`/`str`/`i64` are 3 characters (below
        // `suggest_similar_capped`'s floor) and `bool`→`boolean` (3),
        // `char`→`character` (5) and `string`→`text` (unrelated) all exceed its
        // distance cap.  Distance can reach none of them, so the table is the
        // whole mechanism for this class; edit distance below still catches real
        // typos (`intger`, `bolean`).
        if let Some(alias) = builtin_type_alias(name) {
            return Some(alias.to_string());
        }
        let candidates: Vec<&str> = self
            .definitions
            .iter()
            .filter_map(|d| {
                if !matches!(
                    d.def_type,
                    // `Type` is the base types (`integer`, `text`, …) — without it
                    // a mistyped BUILTIN had no candidates at all, which is why
                    // `intger` used to suggest nothing.
                    DefType::Struct | DefType::Enum | DefType::EnumValue | DefType::Type
                ) {
                    return None;
                }
                // The same question `def_is_authored` answers, asked here of a `&Definition`
                // the iterator already holds rather than of a def number.
                if d.name.starts_with("__") || d.name == "Self" {
                    return None;
                }
                // Filter out single-character names — they're
                // generic-type placeholders (`T`, `K`, `V`, …) on
                // interface declarations; suggesting `T` for an
                // unknown user type is more misleading than helpful.
                if d.name.chars().count() <= 1 {
                    return None;
                }
                Some(d.name.as_str())
            })
            .collect();
        crate::diagnostics::suggest_similar_capped(name, &candidates).map(String::from)
    }

    /// Plan-06 phase 5b' (DESIGN.md D12) — every user-defined
    /// function's def_nr (excludes stdlib `n_*` natives whose code
    /// body is `Value::Null`, excludes structs / enums / constants).
    ///
    /// "User function" = a `DefType::Function` definition with a
    /// non-Null code body.  This includes functions declared in
    /// `default/*.loft` that have explicit loft-body code, but
    /// excludes `#native`-only declarations.  The set is what the
    /// par-safety analyser (phase 5e) iterates over for the
    /// fixed-point classification.
    #[must_use]
    pub fn user_fn_d_nrs(&self) -> Vec<u32> {
        self.definitions
            .iter()
            .enumerate()
            .filter_map(|(idx, def)| {
                if def.def_type == DefType::Function
                    && !matches!(self.bodies[idx].code, Value::Null)
                {
                    Some(idx as u32)
                } else {
                    None
                }
            })
            .collect()
    }

    /// Plan-06 phase 5b' (DESIGN.md D12) — every user fn that calls
    /// `callee_d_nr`, lazily-built and cached on first call.
    ///
    /// Walks every user fn body once collecting `Value::Call(callee, _)`
    /// edges, builds the inverted index `callee → [callers]`, caches
    /// it for the program's lifetime.  `Value::CallRef(local, _)` is
    /// not added to the graph because the actual callee is a runtime
    /// value (a function reference stored in a local variable);
    /// phase 5e's analyser pessimises any caller of a CallRef-routed
    /// fn (treats it as par-unsafe by default).
    ///
    /// Returns an empty slice if `callee_d_nr` has no callers (or
    /// only CallRef-style callers).
    ///
    /// Cost: linear in the call-graph edge count for the first call;
    /// O(1) thereafter.  For a typical loft codebase (~150 stdlib
    /// fns + a few hundred user fns), the build is sub-50 ms.
    pub fn callers_of(&self, callee_d_nr: u32) -> Vec<u32> {
        let map = self.caller_index.get_or_init(|| self.build_caller_index());
        map.get(&callee_d_nr).cloned().unwrap_or_default()
    }

    /// The op-number sets the use / dead-store / ownership walks consult, built once.
    ///
    /// See [`crate::op_sets::OpSets`] for why a `Data`-lived cache is sound for
    /// these (def NAMES never change) when it is not for the body-derived facts of
    /// loft#854.  Rebuilding them per question was ~40 % of a warm-cache startup.
    ///
    /// Staleness is handled by CONSTRUCTION, not by an assertion.  A definition added
    /// after the sets were built would make them stale SILENTLY and in the unsound
    /// direction (a missing `OpSet*` reads as "not a write"), and a `debug_assert`
    /// cannot cover that: `[profile.dev.package.loft]` sets `debug-assertions = false`,
    /// so such a guard is compiled out of the library in every standard build.  So the
    /// definition count is part of the key — a changed table rebuilds rather than
    /// answering from sets that cannot describe it.
    pub(crate) fn op_sets(&self) -> std::sync::Arc<crate::op_sets::OpSets> {
        let n = self.definitions.len();
        let mut slot = self
            .op_sets
            .0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some((at, cached)) = slot.as_ref()
            && *at == n
        {
            return std::sync::Arc::clone(cached);
        }
        let sets = std::sync::Arc::new(crate::op_sets::OpSets::build(self));
        *slot = Some((n, std::sync::Arc::clone(&sets)));
        sets
    }

    /// Internal helper for `callers_of`.  Walks every user fn body,
    /// collects `Value::Call(callee, _)` edges, returns the
    /// inverted `callee → [callers]` map.
    fn build_caller_index(&self) -> HashMap<u32, Vec<u32>> {
        let mut edges: Vec<(u32, u32)> = Vec::new(); // (callee, caller)
        for caller_d_nr in self.user_fn_d_nrs() {
            collect_callees(&self.body(caller_d_nr).code, caller_d_nr, &mut edges);
        }
        let mut map: HashMap<u32, Vec<u32>> = HashMap::new();
        for (callee, caller) in edges {
            map.entry(callee).or_default().push(caller);
        }
        // Deduplicate: a fn that calls another fn many times still
        // counts as one caller.  Sort for stable test output.
        for callers in map.values_mut() {
            callers.sort_unstable();
            callers.dedup();
        }
        map
    }

    /// Post-2c: return the explicit `size(N)` annotation on the definition,
    /// if any.  Used by field allocation and sizeof() to honor `pub type i32 =
    /// integer size(4);` — the size overrides the limit()-based heuristic.
    /// Returns `None` when no annotation was provided (use the heuristic).
    #[must_use]
    pub fn forced_size(&self, dnr: u32) -> Option<u8> {
        if dnr == u32::MAX || (dnr as usize) >= self.definitions.len() {
            return None;
        }
        self.definitions[dnr as usize].forced_size
    }

    /// Return the `def_nr`s of all definitions whose `parent` field equals `parent_nr`.
    /// Used by the interface satisfaction checker (I6) to enumerate an interface's method stubs.
    pub fn children_of(&self, parent_nr: u32) -> impl Iterator<Item = u32> + '_ {
        let first = self
            .definitions
            .get(parent_nr as usize)
            .map_or(u32::MAX, |d| d.first_child);
        std::iter::successors((first != u32::MAX).then_some(first), move |&c| {
            let next = self.definitions[c as usize].next_sibling;
            (next != u32::MAX).then_some(next)
        })
    }

    /// Make `parent` the parent of `child` — the ONE writer of `Definition::parent`, so the
    /// child links cannot disagree with the field they derive from.  A child takes its place
    /// in ascending order, which is the order the table scan this replaced produced.
    pub fn set_parent(&mut self, child: u32, parent: u32) {
        let old = self.definitions[child as usize].parent;
        if old == parent {
            return;
        }
        if (old as usize) < self.definitions.len() {
            let next = self.definitions[child as usize].next_sibling;
            if self.definitions[old as usize].first_child == child {
                self.definitions[old as usize].first_child = next;
            } else {
                let mut c = self.definitions[old as usize].first_child;
                while c != u32::MAX && self.definitions[c as usize].next_sibling != child {
                    c = self.definitions[c as usize].next_sibling;
                }
                if c != u32::MAX {
                    self.definitions[c as usize].next_sibling = next;
                }
            }
        }
        self.definitions[child as usize].parent = parent;
        self.definitions[child as usize].next_sibling = u32::MAX;
        if (parent as usize) < self.definitions.len() {
            let first = self.definitions[parent as usize].first_child;
            if first == u32::MAX || first > child {
                self.definitions[child as usize].next_sibling = first;
                self.definitions[parent as usize].first_child = child;
            } else {
                let mut c = first;
                loop {
                    let next = self.definitions[c as usize].next_sibling;
                    if next == u32::MAX || next > child {
                        self.definitions[child as usize].next_sibling = next;
                        self.definitions[c as usize].next_sibling = child;
                        break;
                    }
                    c = next;
                }
            }
        }
    }

    /// Derive the child links from every definition's `parent` — after a load or a rollback,
    /// where the table was not built through `add_def` + `set_parent`.  Walked in reverse
    /// and pushed at the head, so each list comes out ascending with no scratch space.
    pub(super) fn rebuild_children(&mut self) {
        for d in &mut self.definitions {
            d.first_child = u32::MAX;
            d.next_sibling = u32::MAX;
        }
        for i in (0..self.definitions.len()).rev() {
            let p = self.definitions[i].parent as usize;
            if p < self.definitions.len() {
                self.definitions[i].next_sibling = self.definitions[p].first_child;
                self.definitions[p].first_child = i as u32;
            }
        }
    }

    /// @PLN22 Phase 1 — resolve a variant by name within ONE enum's members
    /// (the `(enum, variant)` scope key).  The single chokepoint every variant
    /// resolution routes through, replacing the bare global `def_nr(name)` +
    /// `parent == e_nr` dance — so two enums may share a variant name and a
    /// variant is never found without a contextual enum.  Returns `u32::MAX`
    /// when `name` is not a variant of `enum_nr`.
    #[must_use]
    pub fn variant_of(&self, enum_nr: u32, name: &str) -> u32 {
        if enum_nr == u32::MAX {
            return u32::MAX;
        }
        self.children_of(enum_nr)
            .find(|&c| self.def_type(c) == DefType::EnumValue && self.def(c).name() == name)
            .unwrap_or(u32::MAX)
    }

    /// @PLN22 Phase 1 — every enum that has a variant named `name`, in
    /// definition order.  Used by the resolver's error path to recognise a bare
    /// variant used with no type context and name the enum(s) to qualify with.
    #[must_use]
    pub fn enums_with_variant(&self, name: &str) -> Vec<u32> {
        let mut out = Vec::new();
        for &i in &self.enum_defs {
            if self.def_type(i) == DefType::Enum && self.variant_of(i, name) != u32::MAX {
                out.push(i);
            }
        }
        out
    }

    /// @PLN22 Phase 1 — resolve a variant by name across every enum defined in
    /// `source` (a library-qualified `lib::Variant`).  Returns the FIRST match;
    /// a library exposing two enums with the same variant name needs the
    /// `lib::Enum::Variant` form to disambiguate (Phase 3 `as` aliasing).
    /// `u32::MAX` when no enum in `source` has the variant.
    #[must_use]
    pub fn variant_in_source(&self, source: u16, name: &str) -> u32 {
        for &i in &self.enum_defs {
            if self.def(i).source == source && self.def_type(i) == DefType::Enum {
                let v = self.variant_of(i, name);
                if v != u32::MAX {
                    return v;
                }
            }
        }
        u32::MAX
    }

    /// # Panics
    /// When no definition on that number is found.
    pub fn def_mut(&mut self, dnr: u32) -> &mut Definition {
        assert_ne!(dnr, u32::MAX, "Unknown definition");
        &mut self.definitions[dnr as usize]
    }

    #[must_use]
    pub fn has_op(&self, op: u16) -> bool {
        self.operators.contains_key(&op)
    }

    #[must_use]
    pub fn operator(&self, op: u16) -> &Definition {
        self.def(self.operators[&op])
    }

    /// The display name of opcode `op`, or `None` when it is not a registered
    /// operator (e.g. the `255` extended-op prefix seen without its ext byte).
    /// Non-panicking companion to `operator` for diagnostics (`LOFT_UAF_GEN`).
    #[must_use]
    pub fn operator_name(&self, op: u16) -> Option<&str> {
        self.operators.get(&op).map(|&d| self.def(d).name.as_str())
    }

    pub fn attr_used(&mut self, d_nr: u32, a_nr: usize) {
        self.used_attributes.insert((d_nr, a_nr));
    }

    /// `@C177`, `(F-Mode)` — a type's own `operator to_text`, the DISPLAY rendering of every
    /// value of the type at every depth: the definition, or `u32::MAX`.  A plain `fn to_text`
    /// is an ordinary function and renders nothing (`@FR-Op-Mark`).
    #[must_use]
    pub fn render_override(&self, type_nr: u32) -> u32 {
        if type_nr == u32::MAX || type_nr >= self.definitions() {
            return u32::MAX;
        }
        let def = self.def(type_nr);
        // A variant held as itself renders as its enum's value (`@FR-F-Render`), so it takes
        // the enum's override.
        let owner = self.display_owner(type_nr);
        if owner != type_nr {
            return self.render_override(owner);
        }
        if def.name().is_empty()
            || !matches!(self.def_type(type_nr), DefType::Struct | DefType::Enum)
        {
            return u32::MAX;
        }
        let mangled = Self::mangle_method(def.name(), &Self::op_key("to_text"));
        // Either lookup can find the hook of another type of that name: kept only when it
        // takes this type (`Self::hook_takes`, the rule `Self::type_hook` states).
        let mut found = self.def_nr(&mangled);
        if found == u32::MAX || !self.hook_takes(found, type_nr) {
            found = self.source_nr(def.source, &mangled);
        }
        if found != u32::MAX && self.hook_takes(found, type_nr) && self.def(found).operator_form() {
            found
        } else {
            u32::MAX
        }
    }

    /// The type whose display a value of `d_nr` takes: a variant's enum (`@FR-F-Render` — a
    /// variant held as itself renders as its enum's value), any other type itself.
    #[must_use]
    pub fn display_owner(&self, d_nr: u32) -> u32 {
        if d_nr < self.definitions() && matches!(self.def_type(d_nr), DefType::EnumValue) {
            let parent = self.def(d_nr).parent;
            if parent != d_nr && parent < self.definitions() {
                return parent;
            }
        }
        d_nr
    }

    /// `@C177` — every type with its own `operator to_text`, as (its store type, the
    /// override): the table the DISPLAY walk of each runtime consults.
    #[must_use]
    pub fn render_overrides(&self) -> Vec<(u16, u32)> {
        (0..self.definitions())
            .filter_map(|d| {
                let o = self.render_override(d);
                let kt = self.def(d).known_type();
                (o != u32::MAX && kt != u16::MAX).then_some((kt, o))
            })
            .collect()
    }

    pub fn def_used(&mut self, d_nr: u32) {
        self.used_definitions.insert(d_nr);
    }

    #[must_use]
    pub fn type_def_nr(&self, tp: &Type) -> u32 {
        match tp {
            Type::Rewritten(t) => self.type_def_nr(t),
            // @PLN25 slice (b): `Optional(τ)` resolves to its base's type def.
            Type::Optional(t) => self.type_def_nr(t),
            Type::Integer(_) => self.source_nr(0, "integer"),
            Type::Boolean => self.source_nr(0, "boolean"),
            Type::Float => self.source_nr(0, "float"),
            Type::Text(_) => self.source_nr(0, "text"),
            Type::Single => self.source_nr(0, "single"),
            Type::Character => self.source_nr(0, "character"),
            Type::Routine(d_nr)
            | Type::Enum(d_nr, _, _)
            | Type::Reference(d_nr, _)
            | Type::Unknown(d_nr) => *d_nr,
            Type::Vector(_, _) => self.source_nr(0, "vector"),
            Type::RefVar(t)
                if matches!(t.base(), Type::Reference(_, _) | Type::Enum(_, true, _)) =>
            {
                self.type_def_nr(t)
            }
            Type::RefVar(_) => self.source_nr(0, "reference"),
            Type::Sorted(_, _, _) => self.source_nr(0, "sorted"),
            Type::Index(_, _, _) => self.source_nr(0, "index"),
            Type::Hash(_, _, _) => self.source_nr(0, "hash"),
            Type::Radix(_, _, _) => self.source_nr(0, "spatial"),
            Type::Trie(_, _, _) => self.source_nr(0, "trie"),
            // P189: look up the synthetic tuple struct registered by
            // `tuple_def` at parse time.  Returns u32::MAX if the
            // tuple shape was never registered (caller must register
            // via `tuple_def` before reaching here, e.g. in `sub_type`
            // when parsing `vector<(...)>`).
            Type::Tuple(types) => self.def_nr(&self.tuple_key(types)),
            // Plan-06 phase 4d.A.2 — fn-ref vector elements use 4-byte
            // i32 d_nr storage.  Route to `i32`'s def_nr (registered as
            // a type alias for `integer size(4)` in `default/01_code.loft`)
            // so the vector storage path treats fn-ref vectors
            // identically to `vector<i32>`.
            Type::Function(..) => self.def_nr("i32"),
            // A generator HANDLE — a 12-byte reference to its frame — stored in a field or an
            // element (loft#1585): the stdlib's `type iterator`, laid out as a stored `DbRef`.
            Type::Iterator(..) => self.source_nr(0, "iterator"),
            _ => u32::MAX,
        }
    }

    /// `@FR-F-Recv` / `@FR-F-ParamRef` — the definition a parameter or receiver NAMES once any
    /// `&` link and `?` wrapper are peeled (`self: &integer` → `integer`, `self: &Tree?` → `Tree`).
    /// [`Self::type_def_nr`] keeps `RefVar(τ) → reference` for layout; method keying, receiver
    /// lookup and interface parameter checks ask this instead.
    #[must_use]
    pub fn referent_def_nr(&self, tp: &Type) -> u32 {
        self.type_def_nr(tp.peel_link())
    }

    /// May a record of def `src` be COPIED into a binding declared as def `dst`?
    ///
    /// The same def, or a VARIANT into its own enum: `types.md (C-Var)` licenses
    /// `Reference(S) ⤳ Enum(E)` for `S ∈ variants(E)`, so `c: E = s` with `s: S` is a
    /// legal bind, and `@FR-B-Copy` says it is a copy like any other.  One home for the
    /// three sites that decide the copy — the parser's dep-strip and the interpreter's
    /// first-bind and rebind arms — so they cannot disagree about which pairs copy; the
    /// native emitter asks only that both sides be records (`Type::heap_def_nr`), and
    /// this is the widest pair the checker lets reach it.
    ///
    /// And the NARROWING a variant cast proves (`@FR-N-Cast`, @C131): `s as Circle` lowers to
    /// `if s is Circle { s } else { … }`, so a `Circle` binding meets the whole `Shape` local
    /// only on the path whose discriminant test holds, and a bind there copies like any other.
    /// Declining it left a RE-BIND (`bl = X; bl = s as Circle`, sunk into the arm as a plain
    /// `bl = s`) on the alias path, so a write through `bl` reached `s` on both backends.  The
    /// cast's own `??` hoist is not a bind that copies; `Function::record_copy_source` declines
    /// it by what it is (`is_overwritten_view`) before this pair is asked.
    #[must_use]
    pub fn copies_as(&self, dst: u32, src: u32) -> bool {
        dst == src
            || (matches!(self.def_type(src), DefType::EnumValue) && self.def(src).parent == dst)
            || (matches!(self.def_type(dst), DefType::EnumValue) && self.def(dst).parent == src)
    }

    #[must_use]
    /// Get the definition number for the given type.
    /// # Panics
    /// When no element of a type exists
    pub fn type_elm(&self, tp: &Type) -> u32 {
        match tp {
            Type::Rewritten(t) => self.type_elm(t),
            // @PLN25: `Optional(τ)` resolves to its base's element def (mirrors the sibling
            // `type_def_nr`). Missing this returned `u32::MAX` → `data.def(MAX)` panic / a
            // silently-skipped field for a nullable vector/field element.
            Type::Optional(t) => self.type_elm(t),
            Type::Integer(_) => self.source_nr(0, "integer"),
            Type::Boolean => self.source_nr(0, "boolean"),
            Type::Float => self.source_nr(0, "float"),
            Type::Text(_) => self.source_nr(0, "text"),
            Type::Single => self.source_nr(0, "single"),
            Type::Character => self.source_nr(0, "character"),
            Type::Routine(d_nr) | Type::Enum(d_nr, _, _) | Type::Reference(d_nr, _) => *d_nr,
            // `&T` is a reference TO `T`, so its element is `T`'s element — the same
            // transparency `Rewritten` and `Optional` have above, and for the same reason: a
            // wrapper is not a container.  Bundled with `Vector` it answered one level short,
            // so `&vector<τ>` gave the VECTOR's def where `vector<τ>` gives τ's: a removal
            // through a `&` parameter then shifted by the vector record's width instead of the
            // element's, and the caller's vector came back with the wrong elements while `len`
            // stayed right (loft#1411).
            Type::RefVar(tp) => self.type_elm(tp),
            Type::Vector(tp, _) => {
                if let Type::Reference(td, _) = **tp {
                    td
                } else {
                    self.type_def_nr(tp)
                }
            }
            Type::Sorted(_, _, _)
            | Type::Index(_, _, _)
            | Type::Hash(_, _, _)
            | Type::Radix(_, _, _)
            | Type::Trie(_, _, _) => self.source_nr(0, "reference"),
            // P189: tuple element types resolve to the synthetic
            // tuple struct registered by `tuple_def`.  Same lookup
            // as `type_def_nr`'s Tuple arm.
            Type::Tuple(types) => self.def_nr(&self.tuple_key(types)),
            // Plan-06 phase 4d.A.2 — fn-ref element types route to
            // `i32` (4-byte int alias) so vector storage is flat.
            // Same lookup as `type_def_nr`'s Function arm.
            Type::Function(..) => self.def_nr("i32"),
            // A generator handle element (loft#1585) — see `type_def_nr`.
            Type::Iterator(..) => self.source_nr(0, "iterator"),
            _ => u32::MAX,
        }
    }
}

#[cfg(test)]
mod caller_graph_tests {
    use crate::data::{Block, Data, DefType, Deps, Type, Value};
    use crate::lexer::Position;

    /// Build a synthetic Data with three user fns:
    ///   fn0: calls fn1
    ///   fn1: calls fn2 + fn2 again (test dedup)
    ///   fn2: leaf (no calls)
    /// Plus a stdlib-style entry (Value::Null body) that should be
    /// excluded from user_fn_d_nrs.
    fn build_test_data() -> Data {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        // fn0: calls fn1 with no args
        let d0 = d.add_def("fn0", &pos, DefType::Function);
        // fn1: calls fn2 twice
        let d1 = d.add_def("fn1", &pos, DefType::Function);
        // fn2: leaf
        let d2 = d.add_def("fn2", &pos, DefType::Function);
        // n_native: stdlib-style (Value::Null body — excluded)
        let _dn = d.add_def("n_native", &pos, DefType::Function);
        // Set codes.
        d.bodies[d0 as usize].code = Value::Call(d1, vec![]);
        d.bodies[d1 as usize].code = Value::Block(Box::new(Block {
            name: "test",
            operators: vec![Value::Call(d2, vec![]), Value::Call(d2, vec![])],
            result: Type::Void,
            scope: 0,
            var_size: 0,
        }));
        d.bodies[d2 as usize].code = Value::Int(42);
        // n_native stays Value::Null.
        d
    }

    #[test]
    fn user_fn_d_nrs_excludes_null_body_natives() {
        let d = build_test_data();
        let user_fns = d.user_fn_d_nrs();
        assert_eq!(user_fns.len(), 3, "fn0/fn1/fn2 only — n_native excluded");
        // fn0/1/2 are at indices 0/1/2.
        assert_eq!(user_fns, vec![0, 1, 2]);
    }

    #[test]
    fn callers_of_finds_direct_callers() {
        let d = build_test_data();
        // fn1's caller is fn0.
        assert_eq!(d.callers_of(1), vec![0]);
        // fn2's caller is fn1 (deduplicated despite two call sites).
        assert_eq!(d.callers_of(2), vec![1]);
    }

    #[test]
    fn callers_of_uncalled_returns_empty() {
        let d = build_test_data();
        // fn0 has no callers.
        let unexpected = d.callers_of(0);
        assert!(unexpected.is_empty(), "{unexpected:?}");
    }

    #[test]
    fn callers_of_caches_after_first_call() {
        let d = build_test_data();
        // First call builds the cache.
        let _ = d.callers_of(1);
        // Cache is now populated.
        assert!(d.caller_index.get().is_some());
        // Second call returns the same answer cheaply.
        assert_eq!(d.callers_of(1), vec![0]);
    }

    /// A call reached only through a `Return` must still record its edge.
    ///
    /// `collect_callees`' fallback was `_ => {}`, and its arms named `Block` / `Insert` / `If`
    /// / `Loop` / `Set` but not `Return` — so `fn f() { return g(); }`, the most ordinary body
    /// there is, contributed NO edge and `callers_of(g)` came back empty. The comment above
    /// that arm asserted the phase-5e tests would catch a missed variant; the only recursion
    /// test built a `Value::If`, so nothing did.
    ///
    /// `Drop` is here for the same reason and `Span` because the parser wraps nodes with it.
    #[test]
    fn callers_of_finds_a_call_under_a_wrapper() {
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let wraps: [(&str, fn(Value) -> Value); 2] = [
            ("Return", |c| Value::Return(Box::new(c))),
            ("Drop", |c| Value::Drop(Box::new(c))),
        ];
        for (label, wrap) in wraps {
            let mut d = Data::new();
            let inner = d.add_def("inner", &pos, DefType::Function);
            let outer = d.add_def("outer", &pos, DefType::Function);
            d.bodies[inner as usize].code = Value::Int(1);
            d.bodies[outer as usize].code = wrap(Value::Call(inner, vec![]));
            assert_eq!(
                d.callers_of(inner),
                vec![outer],
                "a call under a `{label}` must still record its caller edge"
            );
        }
    }

    #[test]
    fn callers_of_walks_block_and_call_args_recursively() {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let d_inner = d.add_def("inner", &pos, DefType::Function);
        let d_outer = d.add_def("outer", &pos, DefType::Function);
        // outer's body wraps inner's call inside an If condition.
        d.bodies[d_inner as usize].code = Value::Int(1);
        d.bodies[d_outer as usize].code = Value::If(
            Box::new(Value::Call(d_inner, vec![])),
            Box::new(Value::Int(0)),
            Box::new(Value::Int(0)),
        );
        assert_eq!(d.callers_of(d_inner), vec![d_outer]);
    }

    /// Regression: the synthetic `main_vector<T>` wrapper (and its
    /// `tuple_def` / `fn_ref_def` siblings) must be stamped `source = 0`.
    /// A cache reload's `rebuild_indices` keys `def_names` on each def's own
    /// `source`, so a wrapper first created under a non-zero source (a `use`d
    /// module) used to lose its global `(name, 0)` binding on a warm start —
    /// `name_type("main_vector<T>", other_source)` then returned `u16::MAX` and
    /// codegen emitted `OpDatabase(db_tp=u16::MAX)` → `claim(size=0)`
    /// "Incomplete record" (the crawler `build_walls` panic).  Stamping
    /// `source = 0` makes the global binding survive the round-trip.
    #[test]
    fn synthetic_vector_wrapper_is_global_source_zero() {
        let mut d = Data::new();
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let foo = d.add_def("Foo", &pos, DefType::Struct);
        let mut lexer = crate::lexer::Lexer::from_str("", "test");
        // Register the wrapper from a NON-zero source (as if from a `use`d module).
        d.source = 5;
        let vd = d.vector_def(&mut lexer, &Type::Reference(foo, Deps::none()));
        assert_eq!(
            d.definitions[vd as usize].source, 0,
            "main_vector<Foo> wrapper must be stamped source=0"
        );
        // After `rebuild_indices` (the cache-reload step) the wrapper must still
        // resolve from a DIFFERENT source via the `(name, 0)` fallback.
        d.rebuild_indices();
        d.source = 7;
        assert_ne!(
            d.def_nr("main_vector<Foo>"),
            u32::MAX,
            "wrapper must resolve cross-source after rebuild_indices"
        );
    }

    /// loft#1519 — a synthetic wrapper is one-to-one with its ELEMENT DEF, never with
    /// the element's diagnostic spelling.
    ///
    /// A generic header's `<T>` placeholder and a program's `struct T` are two different
    /// defs that a DIAGNOSTIC deliberately spells alike (`Data::type_var_spelling` folds
    /// the internally-minted `T#2` back to the `T` the reader wrote).  `Type::name` is the
    /// SCHEMA KEY rather than a renderer, so when that fold reached it too, both defs keyed
    /// `main_vector<T>` and the SECOND to ask got the first's wrapper — the program's
    /// `vector<T>` carrying a `vector` attribute whose element is the placeholder, which
    /// every record-level walk then reads at the placeholder's layout.
    ///
    /// Two placeholders bound by two headers are the same question one level down: they are
    /// distinct defs (`T`, `T#2`) that the fold also spells alike.
    #[test]
    fn vector_wrapper_is_per_element_def_not_per_spelling() {
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let mut d = Data::new();
        let mut lexer = crate::lexer::Lexer::from_str("", "test");

        // A type-var placeholder is a struct with no attributes whose `returned` points at
        // itself — what `is_type_var_placeholder` reads.  `T` and `T#2` are two headers
        // both writing `T`; the second is minted under the internal name.
        let placeholder = |d: &mut Data, name: &str| {
            let n = d.add_def(name, &pos, DefType::Struct);
            d.definitions[n as usize].returned = Type::Reference(n, Deps::none());
            assert!(
                d.is_type_var_placeholder(n),
                "{name} must read as a placeholder"
            );
            n
        };
        let tv1 = placeholder(&mut d, "T");
        let tv2 = placeholder(&mut d, "T#2");

        // The user's `struct T` — a different SOURCE, the same spelling.
        d.source = 1;
        let user = d.add_def("T", &pos, DefType::Struct);

        let w_tv1 = d.vector_def(&mut lexer, &Type::Reference(tv1, Deps::none()));
        let w_tv2 = d.vector_def(&mut lexer, &Type::Reference(tv2, Deps::none()));
        let w_user = d.vector_def(&mut lexer, &Type::Reference(user, Deps::none()));

        assert_ne!(
            w_tv1, w_user,
            "a user `struct T`'s wrapper must not be the `<T>` template's wrapper"
        );
        assert_ne!(
            w_tv1, w_tv2,
            "two headers' placeholders are two defs and want two wrappers"
        );

        // Each wrapper's `vector` attribute must name the element it was minted for — the
        // property the shared def actually broke, and the one a record-level walk reads.
        for (wrapper, elem, what) in [
            (w_tv1, tv1, "<T> template"),
            (w_tv2, tv2, "<T#2> template"),
            (w_user, user, "user struct T"),
        ] {
            let a = d.attr(wrapper, "vector");
            assert_ne!(a, usize::MAX, "{what}: wrapper has no `vector` attribute");
            // `peel_link` before naming variants (@FR-N-Shape): `τ?` is `τ` with a
            // nullability bit over the same layout, and a `&τ` reads through to its
            // referent, so a shape question that matches the bare type answers for one
            // spelling of the shape and silently misses the others.
            let at = d.attr_type(wrapper, a);
            assert!(
                matches!(at.peel_link(), Type::Vector(e, _)
                    if matches!(e.peel_link(), Type::Reference(got, _) if *got == elem)),
                "{what}: wrapper element is not def {elem} — the attribute is {}",
                at.name(&d)
            );
        }

        // The user's `T` keeps the unadorned spelling; only the placeholders step aside,
        // under the `__typevar_` escape `typedef.rs` already mints for their runtime row.
        assert_eq!(d.def_nr("main_vector<T>"), w_user);
        assert_eq!(d.def_nr("main_vector<__typevar_T>"), w_tv1);
        assert_eq!(d.def_nr("main_vector<__typevar_T#2>"), w_tv2);
    }

    /// loft#1519 — the DIAGNOSTIC half of the same arm must not move: a message names the
    /// variable the reader wrote, so `T#2` still reads `T` and neither spelling leaks the
    /// `__typevar_` escape in front of a user.
    #[test]
    fn type_var_diagnostic_spelling_is_unchanged() {
        let pos = Position {
            file: crate::lexer::no_file(),
            line: 0,
            pos: 0,
        };
        let mut d = Data::new();
        let n = d.add_def("T#2", &pos, DefType::Struct);
        d.definitions[n as usize].returned = Type::Reference(n, Deps::none());
        let tp = Type::Vector(Box::new(Type::Reference(n, Deps::none())), Deps::none());
        assert_eq!(tp.source_name(&d), "vector<T>");
        assert_eq!(tp.name(&d), "vector<__typevar_T#2>");
    }
}

#[cfg(test)]
mod children_index_tests {
    use super::*;

    fn data_with(n: u32) -> Data {
        let mut data = Data::new();
        let pos = Position {
            file: "t.loft".into(),
            line: 1,
            pos: 1,
        };
        for i in 0..n {
            data.add_def(&format!("d{i}"), &pos, DefType::EnumValue);
        }
        data
    }

    fn scan(data: &Data, parent: u32) -> Vec<u32> {
        (0..data.definitions.len() as u32)
            .filter(|&i| data.def(i).parent == parent)
            .collect()
    }

    /// The child links answer exactly what the table scan they replaced answered — in
    /// ascending order, whatever order the parents were set in, after a re-parenting, and
    /// after a rebuild from the `parent` fields alone.
    #[test]
    fn children_of_matches_the_scan_in_every_order() {
        let mut data = data_with(12);
        for (child, parent) in [(7, 0), (3, 0), (11, 0), (5, 1), (4, 1), (9, 0), (2, 1)] {
            data.set_parent(child, parent);
        }
        for p in [0, 1, 2] {
            assert_eq!(
                data.children_of(p).collect::<Vec<_>>(),
                scan(&data, p),
                "parent {p}"
            );
        }
        assert_eq!(data.children_of(0).collect::<Vec<_>>(), vec![3, 7, 9, 11]);
        // Re-parent a middle child, then the first, then to nowhere.
        data.set_parent(7, 1);
        data.set_parent(3, 1);
        data.set_parent(2, u32::MAX);
        for p in [0, 1] {
            assert_eq!(
                data.children_of(p).collect::<Vec<_>>(),
                scan(&data, p),
                "parent {p}"
            );
        }
        assert_eq!(data.children_of(1).collect::<Vec<_>>(), vec![3, 4, 5, 7]);
        // The rebuild derives the same lists from the fields alone.
        let before: Vec<Vec<u32>> = (0..12).map(|p| data.children_of(p).collect()).collect();
        data.rebuild_children();
        let after: Vec<Vec<u32>> = (0..12).map(|p| data.children_of(p).collect()).collect();
        assert_eq!(before, after);
        assert!(data.children_of(u32::MAX).next().is_none());
    }
}
