// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
//! @I58 — `@FR-Col-Group`: a call that hands a member of a linked group to a `&` parameter
//! (`add(s.es, 2)`, loft#3466) calls a version of the function made for that field: the
//! parameter is the record the member lies in, and the name the body writes is a `&` link to
//! the field.  It is what `fn add(s: S, k: integer) { v = &s.es; … }` would be, read from the
//! function's own text, so every write in it keeps the other members right by the rules a
//! written link has.  One version for each function and field in a file that calls it, made after the
//! last pass over the bodies, when every signature is final; a version's own calls ask for theirs in
//! turn.

use super::{Argument, Function, Parser, Type, Value};
use crate::data::{Data, DefType, Deps, STD_SOURCE};
use crate::diagnostics::{Level, diagnostic_format};
use crate::lexer::{LexItem, Position};

/// A function, the file that calls it and, for each parameter that is handed a member: its place, the
/// member's struct and field.
pub(crate) type VersionKey = (u32, u16, Vec<(usize, u32, String, bool)>);

/// Parameter `at` of a call is handed the field `field` of a record of `def`; `record` reads
/// that record where the call stands.
#[derive(Clone)]
struct Handed {
    at: usize,
    def: u32,
    field: String,
    record: Value,
    /// Or another list of the record: the link is handed as well.
    several: bool,
}

/// A link of a body that is handed to a call: what holds its record, and its read of the field
/// through it.
struct HandedLink {
    link: u16,
    handed: Handed,
    bind: Option<Value>,
    read: Value,
}

/// The version `parse_function` is reading: its name, its parameters, and the statements ahead of
/// its body, each `name = &record.field`.
pub(crate) struct GroupVersion {
    pub(crate) name: String,
    pub(crate) arguments: Vec<Argument>,
    pub(crate) binds: Vec<[String; 3]>,
    /// The parameters that stay a link, each with the record its list lies in and one such list.
    pub(crate) links: Vec<[String; 3]>,
    /// What the type variables of a generic function are in it.
    pub(crate) type_vars: Vec<(String, u32)>,
    /// Its definition, once the first pass made it.
    made: u32,
}

impl Parser {
    pub(crate) fn mint_group_versions(&mut self) {
        if !self.database.links_records()
            || self.lexer.diagnostics().level() >= Level::Error
            || crate::env_once!(std::env::var_os("LOFT_NO_GROUP_VERSIONS").is_some())
        {
            return;
        }
        let mut work: Vec<u32> = (0..self.data.definitions())
            .filter(|&d| {
                matches!(self.data.def_type(d), DefType::Function)
                    && matches!(self.data.def(d).code, Value::Block(_))
            })
            .collect();
        while let Some(c) = work.pop() {
            work.extend(self.versions_for(c));
        }
    }

    /// Does function `d` take a `&` link to a collection, and have a body to be read again?
    fn takes_member(&self, d: u32) -> bool {
        self.data.text_travels(d) && self.data.has_loft_body(d)
    }

    /// The versions the calls in function `c` ask for that are new, each call pointed at its own.
    fn versions_for(&mut self, c: u32) -> Vec<u32> {
        let mut code = std::mem::replace(&mut self.data.definitions[c as usize].code, Value::Null);
        let mut handed = Vec::new();
        code.walk(&mut |n| {
            if let Value::CallRef(f, args) = n {
                let vars = &self.data.def(c).variables;
                for (_, v) in self.links_of_callref(c, vars, *f, args) {
                    if !handed.contains(&v) {
                        handed.push(v);
                    }
                }
            }
            if let Value::Call(d, args) = n
                && self.takes_member(*d)
            {
                for (a, arg) in self.data.def(*d).attributes().iter().zip(args) {
                    if a.takes_member()
                        && let Some(v) = self.link_handed(c, arg)
                        && !handed.contains(&v)
                    {
                        handed.push(v);
                    }
                }
            }
        });
        let mut made = Vec::new();
        if !handed.is_empty() {
            let outer = std::mem::replace(&mut self.context, c);
            std::mem::swap(
                &mut self.vars,
                &mut self.data.definitions[c as usize].variables,
            );
            let closure = (0..self.vars.count()).find(|&v| self.vars.label(v) == "__closure");
            let outer_closure =
                std::mem::replace(&mut self.closure_param, closure.unwrap_or(u16::MAX));
            let links: Vec<HandedLink> = handed
                .into_iter()
                .filter_map(|v| self.handed_link(&code, v))
                .collect();
            std::mem::swap(
                &mut self.vars,
                &mut self.data.definitions[c as usize].variables,
            );
            self.closure_param = outer_closure;
            self.context = outer;
            if !links.is_empty() {
                let at = *self.data.def(c).position();
                let outer = std::mem::replace(&mut self.context, c);
                self.point_at_versions(&mut code, &links, at, &mut made);
                self.context = outer;
            }
        }
        self.data.definitions[c as usize].code = code;
        made
    }

    /// The links a call through function variable `f` hands to its `&` collection parameters, each
    /// with the parameter's place.
    fn links_of_callref(
        &self,
        c: u32,
        vars: &Function,
        f: u16,
        args: &[Value],
    ) -> Vec<(usize, u16)> {
        let tp = vars.tp(f).peel_link();
        let Type::Function(params, ..) = tp.base() else {
            return Vec::new();
        };
        let read_only = tp
            .function_consts()
            .map_or(0, crate::data::ConstParams::bits);
        params
            .iter()
            .zip(args)
            .enumerate()
            .filter(|(i, (p, _))| is_collection(p) && (*i >= 32 || read_only & (1 << *i) == 0))
            .filter_map(|(i, (_, arg))| Some((i, self.link_handed(c, arg)?)))
            .collect()
    }

    /// The link an argument in function `c` hands over: `OpCreateStack(link)`, or a parameter that is a
    /// link to one of several lists.
    fn link_handed(&self, c: u32, arg: &Value) -> Option<u16> {
        match arg.unspan() {
            Value::Var(v) if self.several_handed.contains_key(&(c, *v)) => Some(*v),
            Value::Call(d, args) if self.data.def(*d).name() == "OpCreateStack" => {
                match args.first()?.unspan() {
                    Value::Var(v) => Some(*v),
                    _ => None,
                }
            }
            Value::Insert(ops) => self.link_handed(c, ops.last()?),
            _ => None,
        }
    }

    /// What link `v` names, where it is a member of a linked group: the record is held in a
    /// variable, as a written link holds it.
    fn handed_link(&mut self, code: &Value, v: u16) -> Option<HandedLink> {
        if let Some((held, def, field)) = self.several_handed.get(&(self.context, v)).cloned() {
            return Some(HandedLink {
                link: v,
                handed: Handed {
                    at: 0,
                    def,
                    field,
                    record: Value::Var(held),
                    several: true,
                },
                bind: None,
                read: Value::Null,
            });
        }
        // A link the function wrote was handed over as the member it names (`hand_over_link`),
        // except in an instance of a generic function, whose template knew no group.
        if self.vars.label(v).is_empty() && !self.instance_origins.contains_key(&self.context) {
            return None;
        }
        let mut binds: Vec<Value> = Vec::new();
        code.walk(&mut |n| {
            if let Value::Set(x, value) = n
                && *x == v
                && !matches!(value.unspan(), Value::Null)
                && !binds.iter().any(|b| b.unspan() == value.unspan())
            {
                binds.push((**value).clone());
            }
        });
        let grouped = |b: &Value| {
            self.in_group(&self.group_holders(Self::checked_read(b).unwrap_or(b), None))
        };
        if binds.len() > 1 && binds.iter().any(grouped) {
            let name = self.vars.shown_name(v).to_string();
            let at = *self.data.def(self.context).position();
            diagnostic_at!(
                self.lexer,
                &at,
                Level::Error,
                "`{name}` links one of several lists where it is handed over, and what is written \
                 enters the other lists of its struct as well — give each list a link of its own"
            );
            return None;
        }
        let mut read = binds.into_iter().next()?;
        if let Value::Call(_, args) = read.unspan()
            && let Some(Value::Int(off)) = args.get(1).map(Value::unspan)
            && self.captured_member(&read) == Some(*off)
            && let Some((record, def, field)) =
                self.captured_handed.get(&(self.context, *off)).cloned()
        {
            return Some(HandedLink {
                link: v,
                handed: Handed {
                    at: 0,
                    def,
                    field,
                    record,
                    several: true,
                },
                bind: None,
                read: Value::Null,
            });
        }
        let holders = self.group_holders(Self::checked_read(&read).unwrap_or(&read), None);
        if !self.in_group(&holders) {
            return None;
        }
        let (tp, off) = (holders[0].tp, holders[0].off);
        let def = (0..self.data.definitions()).find(|&d| {
            self.data.def(d).known_type() == tp
                && matches!(self.data.def_type(d), DefType::Struct | DefType::EnumValue)
        })?;
        let field = self.database.field_index_at(tp, off)?;
        let field = self.database.name_of_field(tp, field)?.to_string();
        let link_tp = self.vars.tp(v).clone();
        let bind = self.hold_group_record(&mut read, &link_tp, v);
        let record = match &bind {
            Some(Value::Set(held, _)) => Value::Var(*held),
            _ => match Self::checked_read(&read).unwrap_or(&read).unspan() {
                Value::Call(_, args) => args.first()?.clone(),
                _ => return None,
            },
        };
        Some(HandedLink {
            link: v,
            handed: Handed {
                at: 0,
                def,
                field,
                record,
                several: false,
            },
            bind,
            read,
        })
    }

    /// Bind each link of `links` in `n` through its held record, and point each call that is
    /// handed one at the version for its fields.
    fn point_at_versions(
        &mut self,
        n: &mut Value,
        links: &[HandedLink],
        at: Position,
        made: &mut Vec<u32>,
    ) {
        let at = if let Value::Span(b) = n { b.0 } else { at };
        if let Value::Set(v, value) = n
            && let Some(l) = links.iter().find(|l| l.link == *v)
            && !matches!(value.unspan(), Value::Null)
        {
            if let Some(bind) = &l.bind {
                let link = Value::Set(*v, Box::new(l.read.clone()));
                let mut bind = bind.clone();
                self.point_at_versions(&mut bind, links, at, made);
                *n = Value::Insert(vec![bind, link]);
            } else {
                self.point_at_versions(value, links, at, made);
            }
            return;
        }
        n.for_each_child_mut(&mut |c| self.point_at_versions(c, links, at, made));
        if let Value::CallRef(f, args) = n {
            let vars = &self.data.def(self.context).variables;
            let refused = self
                .links_of_callref(self.context, vars, *f, args)
                .into_iter()
                .find_map(|(_, v)| links.iter().find(|l| l.link == v));
            if let Some(l) = refused {
                let holder = self.data.def(l.handed.def).original_name();
                let (name, field) = (vars.shown_name(*f), &l.handed.field);
                diagnostic_at!(
                    self.lexer,
                    &at,
                    Level::Error,
                    "`{field}` of `{holder}` keeps its records together with another collection, \
                     and which function `{name}` holds is not known here, so what it writes would \
                     miss that one — call the function by its name, or hand over the `{holder}`"
                );
            }
            return;
        }
        let Value::Call(d, args) = n else {
            return;
        };
        if !self.takes_member(*d) {
            return;
        }
        let handed: Vec<Handed> = self
            .data
            .def(*d)
            .attributes()
            .iter()
            .zip(args.iter())
            .enumerate()
            .filter(|(_, (a, _))| a.takes_member())
            .filter_map(|(i, (_, arg))| {
                let v = self.link_handed(self.context, arg)?;
                let l = links.iter().find(|l| l.link == v)?;
                Some(Handed {
                    at: i,
                    ..l.handed.clone()
                })
            })
            .collect();
        if handed.is_empty() {
            return;
        }
        let Some(to) = self.group_version(*d, &handed, at, made) else {
            return;
        };
        for h in handed.into_iter().rev() {
            if h.several {
                args.insert(h.at, h.record);
                continue;
            }
            match args[h.at].unspan_mut() {
                Value::Insert(ops) => {
                    ops.pop();
                    ops.push(h.record);
                }
                arg => *arg = h.record,
            }
        }
        *d = to;
    }

    /// The version of function `d` whose parameters `handed` are the records those fields lie in.
    fn group_version(
        &mut self,
        d: u32,
        handed: &[Handed],
        call: Position,
        made: &mut Vec<u32>,
    ) -> Option<u32> {
        use std::fmt::Write as _;
        // An instance of a generic function is its template's text, in its template's file.
        let written = self.instance_origins.get(&d).map_or(d, |(t, _)| *t);
        let def = self.data.def(d);
        let source = self.data.def(written).source;
        // `@` occurs in no other key, and every name decoder cuts at it: the version is the
        // author's function in every message, trace and profile.
        let mut name = format!("{}@of", self.data.def(written).original_name());
        if !def.name().starts_with("n_") {
            name += &def.name().replace('@', ".");
        }
        for h in handed {
            let _ = write!(
                name,
                "_{}_{}_{}",
                h.at,
                self.data.def(h.def).name(),
                if h.several { "any" } else { &h.field }
            );
        }
        let home = self.data.def(self.context).source;
        if home != source {
            let _ = write!(name, "_in_{}", self.data.source_label(home));
        }
        let key = (
            d,
            home,
            handed
                .iter()
                .map(|h| (h.at, h.def, h.field.clone(), h.several))
                .collect::<Vec<_>>(),
        );
        if let Some(known) = self.group_versions.get(&key) {
            return (*known != u32::MAX).then_some(*known);
        }
        // Two structs of one name in two files each have their version.
        while self.group_version_names.contains(&name) {
            name.push('_');
        }
        self.group_version_names.insert(name.clone());
        let outer = std::mem::replace(&mut self.data.source, source);
        let t = self.read_as_version(d, &name, handed, call);
        made.extend(t);
        self.group_versions.insert(key, t.unwrap_or(u32::MAX));
        self.data.source = outer;
        t
    }

    /// Function `d` with the records of `handed` as parameters.
    fn as_version(
        &self,
        d: u32,
        name: &str,
        handed: &[Handed],
        type_vars: &[(String, u32)],
        made: u32,
    ) -> GroupVersion {
        let mut version = GroupVersion {
            name: name.to_string(),
            arguments: Vec::new(),
            binds: Vec::new(),
            links: Vec::new(),
            type_vars: type_vars.to_vec(),
            made,
        };
        for (i, a) in self.data.def(d).attributes().iter().enumerate() {
            let label = a.name.clone();
            if a.hidden {
                continue;
            }
            let mut arg = Argument {
                name: label.clone(),
                typedef: a.typedef.without_deps(),
                default: Value::Null,
                constant: a.value_const,
                ref_pos: (0, 0),
                const_pos: (0, 0),
                name_made: false,
            };
            if let Some(h) = handed.iter().find(|h| h.at == i) {
                let link = h.several.then(|| arg.clone());
                arg.name = format!("__of_{label}");
                arg.typedef = Type::Reference(h.def, Deps::none());
                arg.constant = false;
                let named = [label, arg.name.clone(), h.field.clone()];
                if let Some(link) = link {
                    version.links.push(named);
                    version.arguments.push(arg);
                    arg = link;
                } else {
                    version.binds.push(named);
                }
            }
            version.arguments.push(arg);
        }
        version
    }

    /// Read function `d` again, from its own file, through the two passes a function takes.
    fn read_as_version(
        &mut self,
        d: u32,
        name: &str,
        handed: &[Handed],
        call: Position,
    ) -> Option<u32> {
        let (template, bindings) = self
            .instance_origins
            .get(&d)
            .cloned()
            .unwrap_or((d, Vec::new()));
        let written = self.data.def(template).original_name().clone();
        let Some(from) = self.text_after_parameters(template) else {
            diagnostic_at!(
                self.lexer,
                &call,
                Level::Error,
                "`{written}` cannot be handed this collection: its text is not at hand"
            );
            return None;
        };
        let type_vars: Vec<(String, u32)> = bindings
            .iter()
            .map(|(var, tp)| {
                let spelled = Data::type_var_spelling(self.data.def(*var).name()).to_string();
                (spelled, self.type_named(tp))
            })
            .collect();
        let types = self.data.definitions();
        let walks = self.loop_walks.len();
        let home = self.data.def(self.context).source;
        let mut made = u32::MAX;
        let lambdas = format!("{}:{name}", self.data.source);
        let mark = self.lexer.diagnostics().mark();
        let errors = self.lexer.diagnostics().error_count();
        let outer_vars = std::mem::replace(&mut self.vars, Function::new("", from.file.as_str()));
        let outer_context = self.context;
        let outer_default = std::mem::replace(&mut self.default, self.data.source == STD_SOURCE);
        for first in [true, false] {
            // Both passes number the body's lambdas from the first.
            self.lambda_counters.remove(&lambdas);
            self.group_version = Some(self.as_version(d, name, handed, &type_vars, made));
            self.first_pass = first;
            crate::diagnostics::set_first_pass(first);
            if !self.lexer.resume_at(from) {
                self.lexer.switch(from.file.as_str());
                self.lexer.resume_at(from);
            }
            self.parse_function();
            made = std::mem::replace(&mut self.version_read, u32::MAX);
            if first {
                self.lay_out_new_records(types);
            }
        }
        self.loop_walks.truncate(walks);
        self.group_version = None;
        self.default = outer_default;
        self.context = outer_context;
        self.vars = outer_vars;
        // What reading it again says was said of the function already.  Only an error is new: a
        // write in it has no form for a member of a group, and that is for the call to hear.
        let refused = (self.lexer.diagnostics().error_count() > errors)
            .then(|| {
                self.lexer.diagnostics().entries()[mark.0..]
                    .iter()
                    .find(|e| e.level >= Level::Error)
                    .map(|e| (e.line, e.message.clone()))
            })
            .flatten();
        self.give_to_the_caller(types, home);
        self.lexer.rewind_diagnostics(mark);
        if let Some((line, message)) = refused {
            diagnostic_at!(
                self.lexer,
                &call,
                Level::Error,
                "`{written}` cannot be handed this collection, for what it does at line {line}: \
                 {message}"
            );
        }
        (made != u32::MAX).then_some(made)
    }
}

impl Parser {
    /// Where the text after function `d`'s parameters starts: its result or its `{`.  Found from
    /// where its definition says it was declared, so a function whose file was placed from its
    /// header has one too.
    fn text_after_parameters(&mut self, d: u32) -> Option<Position> {
        let declared = *self.data.def(d).position();
        let written = self.data.def(d).original_name().clone();
        let mark = self.lexer.diagnostics().mark();
        let mut found = None;
        for line in (1..=declared.line).rev() {
            let start = Position {
                line,
                pos: 1,
                ..declared
            };
            if !self.lexer.resume_at(start) {
                self.lexer.switch(declared.file.as_str());
                if !self.lexer.resume_at(start) {
                    break;
                }
            }
            if !self.at_function(&written) {
                continue;
            }
            let mut depth = 0;
            while self.lexer.peek().has != LexItem::None {
                let closes = self.lexer.peek_token(")");
                if self.lexer.peek_token("(") {
                    depth += 1;
                } else if closes {
                    depth -= 1;
                }
                self.lexer.cont();
                if closes && depth == 0 {
                    break;
                }
            }
            if *self.lexer.pos() == declared {
                found = Some(*self.lexer.peek_pos());
                break;
            }
        }
        self.lexer.rewind_diagnostics(mark);
        found
    }

    /// Does the declaration of a function called `name` start here?  Its `fn` may stand on the
    /// line before its name.
    fn at_function(&mut self, name: &str) -> bool {
        let _ = self.lexer.has_token("pub");
        self.lexer.has_token("fn") && self.lexer.has_identifier().as_deref() == Some(name)
    }

    /// A definition that names type `tp`, for a type variable to stand for.
    fn type_named(&mut self, tp: &Type) -> u32 {
        // A `S?` is a type of its own, and no name of `S` stands for it.
        if std::ptr::eq(tp.base(), tp)
            && let Type::Reference(d, _) | Type::Enum(d, _, _) = tp.base()
        {
            return *d;
        }
        let outer = std::mem::replace(&mut self.data.source, STD_SOURCE);
        let name = format!("{}@{}", tp.source_name(&self.data), self.data.definitions());
        let d = self
            .data
            .add_made_def(&name, self.lexer.pos(), DefType::Type);
        self.data.definitions[d as usize].returned = tp.without_deps();
        self.data.source = outer;
        d
    }

    /// A version, its lambdas and their closures are declared by the file whose call asked for
    /// them, as those of a generic's instance are: the function's own file is built without them.
    fn give_to_the_caller(&mut self, start: u32, home: u16) {
        for d in start..self.data.definitions() {
            let def = &mut self.data.definitions[d as usize];
            if !def.made {
                continue;
            }
            if def.label().starts_with("n___lambda_") {
                def.synthetic = Some("lambda_instance");
            } else if def.label().starts_with("__closure_") {
                def.synthetic = Some("closure_instance");
            }
            self.data.declare_in(d, home);
        }
    }

    /// The storage of the records declared from `start` on: the closures of a version.
    fn lay_out_new_records(&mut self, start: u32) {
        for d in start..self.data.definitions() {
            if self.data.def_type(d) == DefType::Struct && self.data.def(d).known_type() == u16::MAX
            {
                crate::typedef::fill_database(&mut self.data, &mut self.database, d);
                self.database.lay_out_record(self.data.def(d).known_type());
            }
        }
    }

    /// The definition of the version `parse_function` is reading.
    pub(super) fn declare_version(
        &mut self,
        version: &GroupVersion,
        arguments: &[Argument],
    ) -> u32 {
        self.version_read = if self.first_pass {
            self.data
                .add_made_fn(&mut self.lexer, &version.name, arguments)
        } else {
            version.made
        };
        self.version_read
    }
}

fn is_collection(tp: &Type) -> bool {
    matches!(tp.base(), Type::RefVar(inner) if crate::data::is_collection(inner.base()))
}
