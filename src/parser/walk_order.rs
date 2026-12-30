// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I58 — Parser (two-pass recursive descent to IR)

//! `@FR-F-Order` (@PLN251 O2, O3) — the body sweep and the final walk read bodies callee first.
//!
//! Under `LOFT_WALK_ORDER=mention` each walk still goes through each file from the top, so every
//! `use`, import and item is met where it stands, but before it reads a function's body it
//! reads, first, every unread body that body needs, in this file or another.  The graph is
//! the item index's own: an edge from a body to every function a name in its mention set
//! reaches (`Lexer::mention_of`) in its own file or a file it reaches, and the groups of bodies
//! that reach each other walked as one (design.md § The order; `scripts/late_reads.py` reads
//! the same graph).  Before body `d`: the groups `d`'s group reaches, each after the groups it
//! reaches (depth first, the groups a group reaches taken by where their first member starts),
//! each group's members in source order; then the members of `d`'s own group above `d`.  What
//! a body reads first follows from its own file and the files it reaches alone, so a file's
//! walk is the same in every build it is in (@PLN249's gate).  A body read ahead is stepped
//! over when the walk reaches it.  The body sweep (pass 1) and each
//! final walk (pass 2) read in this order; `LOFT_WALK_ORDER=lookahead` takes the body sweep
//! alone.  A group's members are read in source order, so a member reads one above it by its
//! final row, as in source order.  `LOFT_TRACE_WALK=1` prints each body read ahead: `walk <f>
//! before <g>` on the body sweep, `final <f> before <g>` on a final walk, each name followed by
//! its file when the body read ahead is in another file.

use super::Parser;
use crate::data::{DefType, Value};
use crate::lexer::Position;
use std::collections::{HashMap, HashSet};

/// A function in the walk's graph: its file's source, where its item starts (the file by its
/// canonical path, line, column) and the names its body mentions.
type Node = (u16, (String, u32, u32), Vec<String>);

/// The walk state of the body sweep in mention order.
#[derive(Default)]
pub(crate) struct Walk {
    /// Each function the header sweep declared: its file, where its item starts (its marks
    /// included) and where the item after it starts.
    items: HashMap<u32, (u16, Position, (u32, u32))>,
    /// The function whose item starts at a place.
    at: HashMap<(u16, u32, u32), u32>,
    /// Each function's group.
    group: HashMap<u32, usize>,
    /// Each group's members, by where they start.
    members: Vec<Vec<u32>>,
    /// The groups each group reaches, by where their first member starts.
    succ: Vec<Vec<usize>>,
    /// Where each function starts: its file's rank among the canonical paths, line and column.
    start: HashMap<u32, (u32, u32, u32)>,
    /// The bodies this sweep has read.
    read: HashSet<u32>,
    /// @PLN249 B18 — the placed functions in the graph (a lone job's partners): read in every
    /// walk, as their bodies are no part of this build.
    placed: HashSet<u32>,
    /// Where the sweep goes back to after a body it read ahead, whether the `pub` of the
    /// item there was already read (`Parser::pub_taken`: a file's first definition), the line
    /// last marked, and the file's source.
    back: Option<(Position, bool, u32, u16)>,
    /// The function the header sweep just declared, waiting for its item's start.
    last: Option<u32>,
    /// Each item's place in the order the header sweep read the items, by where it starts.
    seq: HashMap<(u16, u32, u32), u32>,
    /// Every `use` name the header sweep bound, with its library's source: a body read ahead
    /// in a file whose `use`s this pass has not reached yet resolves its qualifiers by them.
    uses: Vec<(String, u16)>,
    /// The `use` names lent to the body read ahead, taken back when the sweep goes back.
    lent: Vec<String>,
    /// The items whose `pub` the `use` region took (`Parser::pub_taken`: a file's first
    /// definition), by where they start: a walk that resumes at one takes the `pub` again.
    pub_taken: HashSet<(u16, u32, u32)>,
    /// The walk being read, counted from every walk's start and end (O4's diagnostic order).
    number: u32,
}

/// The operator forms a symbol calls without naming them, by their name's prefix.
fn forms(symbol: &str) -> &'static [&'static str] {
    match symbol {
        "+" | "+=" => &["#plus"],
        "-" => &["#minus", "#negate"],
        "-=" => &["#minus"],
        "*" | "*=" => &["#times"],
        "/" | "/=" => &["#divided_by"],
        "%" | "%=" => &["#remainder"],
        "as" => &["#to_"],
        "for" => &["#next"],
        "\"" => &["#lit", "#hole_"],
        "<" | "<=" | ">" | ">=" | "==" | "!=" | "<=>" => &["#compare"],
        _ => &[],
    }
}

/// A definition's length-prefixed part: `t_4Type_f` gives (`Type`, `f`).
fn split(name: &str) -> Option<(&str, &str)> {
    let rest = name
        .strip_prefix("t_")
        .or_else(|| name.strip_prefix("f_"))?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let len: usize = rest[..digits].parse().ok()?;
    let owner = rest.get(digits..digits + len)?;
    Some((owner, rest[digits + len..].trim_start_matches('_')))
}

/// The name a definition is mentioned by: `n_f`, `t_4Type_f` and `f_<spelling>_f` are `f`.
fn short(name: &str) -> &str {
    name.strip_prefix("n_")
        .or_else(|| split(name).map(|(_, f)| f))
        .unwrap_or(name)
}

/// The type a method `t_<LEN><Type>_…` belongs to.
fn owner(name: &str) -> Option<&str> {
    name.starts_with("t_")
        .then(|| split(name).map(|(o, _)| o))
        .flatten()
}

/// Each node's group (by its root) over `edges`, Tarjan's algorithm without recursion.
fn groups(edges: &[Vec<usize>]) -> Vec<usize> {
    let n = edges.len();
    let mut index = vec![usize::MAX; n];
    let mut low = vec![0; n];
    let mut on = vec![false; n];
    let mut stack = Vec::new();
    let mut comp = vec![usize::MAX; n];
    let mut counter = 0;
    for root in 0..n {
        if index[root] != usize::MAX {
            continue;
        }
        index[root] = counter;
        low[root] = counter;
        counter += 1;
        stack.push(root);
        on[root] = true;
        let mut call: Vec<(usize, usize)> = vec![(root, 0)];
        while let Some(&(v, e)) = call.last() {
            if e < edges[v].len() {
                call.last_mut().expect("a frame").1 += 1;
                let w = edges[v][e];
                if index[w] == usize::MAX {
                    index[w] = counter;
                    low[w] = counter;
                    counter += 1;
                    stack.push(w);
                    on[w] = true;
                    call.push((w, 0));
                } else if on[w] {
                    low[v] = low[v].min(index[w]);
                }
                continue;
            }
            call.pop();
            if let Some(&(p, _)) = call.last() {
                low[p] = low[p].min(low[v]);
            }
            if low[v] == index[v] {
                while let Some(w) = stack.pop() {
                    on[w] = false;
                    comp[w] = v;
                    if w == v {
                        break;
                    }
                }
            }
        }
    }
    comp
}

/// The indexed functions by the names a body mentions them with: a mention looks its functions
/// up, so the edges cost what the mentions cost and not every name for each of them.
struct Lookup<'a> {
    by_short: HashMap<&'a str, Vec<usize>>,
    /// The short names in order: a prefix is a range of them.
    by_prefix: Vec<(&'a str, usize)>,
    /// An owner's `#` names.
    hashed_of: HashMap<&'a str, Vec<usize>>,
}

impl<'a> Lookup<'a> {
    fn new(names: &'a [String]) -> Self {
        let mut by_short: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut by_prefix: Vec<(&str, usize)> = Vec::with_capacity(names.len());
        let mut hashed_of: HashMap<&str, Vec<usize>> = HashMap::new();
        for (i, name) in names.iter().enumerate() {
            let s = short(name);
            by_short.entry(s).or_default().push(i);
            by_prefix.push((s, i));
            if s.starts_with('#')
                && let Some(o) = owner(name)
            {
                hashed_of.entry(o).or_default().push(i);
            }
        }
        by_prefix.sort_unstable();
        Self {
            by_short,
            by_prefix,
            hashed_of,
        }
    }

    /// Every function the mention `m` may call, added to `out`.
    fn mentioned(&self, m: &str, out: &mut Vec<usize>) {
        out.extend(self.by_short.get(m).into_iter().flatten());
        for form in forms(m) {
            let from = self.by_prefix.partition_point(|(name, _)| name < form);
            out.extend(
                self.by_prefix[from..]
                    .iter()
                    .take_while(|(name, _)| name.starts_with(form))
                    .map(|(_, j)| *j),
            );
        }
        out.extend(self.hashed_of.get(m).into_iter().flatten());
    }
}

impl Parser {
    /// Is the body sweep to read in mention order?  Yes, unless `LOFT_WALK_ORDER=source`,
    /// the source-order walk kept for bisecting.
    fn walks_in_mention_order() -> bool {
        crate::env_once!(std::env::var("LOFT_WALK_ORDER").map_or(true, |v| v != "source"))
    }

    /// Are the final walks to read in mention order too?  Yes, unless `LOFT_WALK_ORDER` is
    /// `source`, or `lookahead` (mention order for the body sweep alone).
    fn walks_final_in_mention_order() -> bool {
        crate::env_once!(
            std::env::var("LOFT_WALK_ORDER").map_or(true, |v| v != "source" && v != "lookahead")
        )
    }

    /// A final walk starts: with no body of it read, and what it reports after what came
    /// before.  Every driver's pass 2 starts here (`reparse_main`, `parse_source`,
    /// `parse_virtual`, `parse_str`, `parse_snippet`).
    pub(super) fn begin_walk(&mut self) {
        self.walk_restart();
        self.walk_boundary();
    }

    /// @PLN249 B18 — is `e` a placed function the whole program's body sweep reads after the
    /// body being read?  A member of that body's own group starting below it is (a group is
    /// read in source order); every other function it reaches is read before it.  Its caller
    /// then sees its signature as the header sweep declared it (`Data::declared_attrs`).
    pub(super) fn walks_later(&self, e: u32) -> bool {
        self.sweeping_bodies() && self.read_later(e)
    }

    /// [`Self::walks_later`] on either walk of the bodies: the body sweep or a final walk.
    /// Such a function's row is late (`Parser::row_of`), as the whole program's is.
    pub(super) fn read_later(&self, e: u32) -> bool {
        let d = self.context;
        (self.sweeping_bodies() || (!self.first_pass && Self::walks_final_in_mention_order()))
            && self.walk.placed.contains(&e)
            && self
                .walk
                .group
                .get(&e)
                .is_some_and(|g| self.walk.group.get(&d) == Some(g))
            && self.walk.start.get(&e) > self.walk.start.get(&d)
    }

    pub(super) fn walk_restart(&mut self) {
        self.walk.read.clone_from(&self.walk.placed);
        self.walk.back = None;
    }

    /// The header sweep is to start: no function is indexed yet.
    pub(super) fn walk_clear(&mut self) {
        let number = self.walk.number;
        self.walk = Walk::default();
        self.walk.number = number;
    }

    /// A walk starts or ends: what is found from here on comes after what was found before
    /// (`Diagnostics::order_by_walk`).
    pub(super) fn walk_boundary(&mut self) {
        self.walk.number += 1;
        self.lexer.set_walk_key((self.walk.number, 0));
    }

    /// The item loop is about to read the item at `at`: what it finds is that item's.  The
    /// header sweep gives each item its place.
    pub(super) fn walk_item_key(&mut self, at: Position) {
        let key = (self.data.source, at.line, at.pos);
        if self.sweeping_headers() {
            let next = u32::try_from(self.walk.seq.len()).unwrap_or(u32::MAX) + 1;
            self.walk.seq.entry(key).or_insert(next);
            if self.pub_taken {
                self.walk.pub_taken.insert(key);
            }
        }
        if let Some(&seq) = self.walk.seq.get(&key) {
            self.lexer.set_walk_key((self.walk.number, seq));
        }
    }

    /// The parse is done: its diagnostics go to the parser's, under `LOFT_WALK_ORDER` first put
    /// in the order a walk in source order finds them (@PLN251 O4).
    pub(super) fn fill_diagnostics_in_walk_order(&mut self) {
        if Self::walks_in_mention_order() {
            self.lexer.order_diagnostics_by_walk();
        }
        self.diagnostics.fill(self.lexer.diagnostics());
    }

    /// The header sweep declared function `d`; its item's start comes with
    /// [`note_walk_item`](Self::note_walk_item).
    pub(super) fn note_walk_fn(&mut self, d: u32) {
        self.walk.last = Some(d);
    }

    /// The header sweep is reading the fields of generic type `d`.  A default there that became a
    /// function is a generic function, whose body is read with the type: the walk orders such a
    /// type as it orders a function, so that a body that builds an instance is read after it.
    pub(super) fn note_walk_type(&mut self, d: u32) {
        if self.sweeping_headers() {
            self.walk.last = Some(d);
            self.lexer.mentions = Some(std::collections::BTreeSet::new());
        }
    }

    /// Does a field of generic type `d`, or of a variant of it, hold a default that became a
    /// function?
    fn has_default_function(&self, d: u32) -> bool {
        let calls = |at: u32| {
            self.data.def(at).attributes().iter().any(|a| {
                matches!(a.value.unspan(), Value::Call(f, _)
                    if self.data.def_type(*f) == DefType::Generic)
            })
        };
        calls(d) || (0..self.data.definitions()).any(|v| self.data.def(v).parent == d && calls(v))
    }

    /// The header sweep read the item that starts at `start`: if it declared a function, or a
    /// generic type whose default is one, index where the item starts and ends.
    pub(super) fn note_walk_item(&mut self, start: Position) {
        let Some(d) = self.walk.last.take() else {
            return;
        };
        if !self.sweeping_headers() {
            return;
        }
        if self.data.def_type(d) == DefType::TypeTemplate {
            let names = self.lexer.mentions.take().unwrap_or_default();
            if !self.has_default_function(d) {
                return;
            }
            self.mentions.insert(d, names);
        }
        let end = *self.lexer.peek_pos();
        let key = (self.data.source, start.line, start.pos);
        self.walk.at.insert(key, d);
        self.walk
            .items
            .insert(d, (self.data.source, start, (end.line, end.pos)));
    }

    /// The functions the walk orders: each with its file, where its item starts and the names
    /// its body mentions.  Records each walked function's marks for its header.
    fn walk_nodes(&mut self) -> HashMap<u32, Node> {
        // Each function the sweep walks: its file, where its item starts, what its body names.
        // Its file by the path the file system knows it by — not its source number, which
        // follows the order the program reached the files, nor the path a `use` spelled,
        // relative in one build and absolute in another — then line and column.
        let mut node_of: HashMap<u32, Node> = HashMap::new();
        // A file is canonicalised once, however many items it holds.
        let mut canon: HashMap<&str, String> = HashMap::new();
        for (d, (source, at, _)) in &self.walk.items {
            let names: Vec<String> = self
                .mentions
                .get(d)
                .map(|m| m.iter().cloned().collect())
                .unwrap_or_default();
            // (A header names functions alone.)
            if self.data.def_type(*d) != DefType::TypeTemplate {
                self.data
                    .walk_marks
                    .insert(*d, (at.line, at.pos, names.clone()));
            }
            let file = canon
                .entry(at.file.as_str())
                .or_insert_with(|| crate::file_access::plain_canonical_str(at.file.as_str()))
                .clone();
            node_of.insert(*d, (*source, (file, at.line, at.pos), names));
        }
        // @PLN249 B18 — a job that builds one member of a `use` cycle alone places the files
        // that reach back to it.  The whole program walks their functions, whose mentions may
        // join two of the member's bodies in one group: each enters the graph from its header
        // (`Header::mentions`), read already, so it orders the walk and is never walked.
        #[cfg(feature = "mmap")]
        if !self.data.lone_sources.is_empty() {
            for p in &self.placed_headers {
                let Some(&first) = p.defs.first() else {
                    continue;
                };
                let source = self.data.def(first).source;
                let reached = self.data.reached_from(source);
                if !self.data.lone_sources.iter().any(|l| reached.contains(l)) {
                    continue;
                }
                let Some(file) = self.data.source_file(source) else {
                    continue;
                };
                let file = crate::file_access::plain_canonical_str(file);
                for (i, line, pos, names) in &p.header.mentions {
                    let Some(&d) = p.defs.get(*i as usize) else {
                        continue;
                    };
                    node_of.insert(d, (source, (file.clone(), *line, *pos), names.clone()));
                    self.walk.placed.insert(d);
                    self.walk.read.insert(d);
                }
            }
        }
        node_of
    }

    /// Between the sweeps: each indexed function's place in the walk, from the mention sets.
    pub(super) fn walk_rank(&mut self) {
        if !Self::walks_in_mention_order() {
            return;
        }
        self.walk.uses = self.data.use_name_pairs();
        let node_of = self.walk_nodes();
        let mut nodes: Vec<u32> = node_of.keys().copied().collect();
        nodes.sort_by_key(|d| {
            let (source, (_, line, pos), _) = &node_of[d];
            (*source, *line, *pos, *d)
        });
        let names: Vec<String> = nodes
            .iter()
            .map(|d| self.data.def(*d).name().to_string())
            .collect();
        let lookup = Lookup::new(&names);
        // A body calls a function of its own file or of a library its file reaches
        // (`@FR-F-Reach`): a name reaches no function of a file that only uses this one.  So a
        // group is the same in every build its files are in, whatever other files use them —
        // a file built alone has the groups of the whole program (@PLN249's gate).
        let mut reach: HashMap<u16, HashSet<u16>> = HashMap::new();
        for d in &nodes {
            let source = node_of[d].0;
            reach.entry(source).or_insert_with(|| {
                let mut r = self.data.reached_from(source);
                r.insert(source);
                r
            });
        }
        let source_of: Vec<u16> = nodes.iter().map(|d| node_of[d].0).collect();
        let edges: Vec<Vec<usize>> = nodes
            .iter()
            .enumerate()
            .map(|(i, d)| {
                let reaches = &reach[&source_of[i]];
                let mut out: Vec<usize> = Vec::new();
                for m in &node_of[d].2 {
                    lookup.mentioned(m, &mut out);
                }
                out.retain(|&j| reaches.contains(&source_of[j]));
                out.sort_unstable();
                out.dedup();
                out
            })
            .collect();
        let comp = groups(&edges);
        // Where each item starts: its file stands in the key as its rank among the files, which
        // orders as its path does, so the key is three integers, read without a clone.
        let mut paths: Vec<&str> = nodes.iter().map(|d| node_of[d].1.0.as_str()).collect();
        paths.sort_unstable();
        paths.dedup();
        let starts: HashMap<u32, (u32, u32, u32)> = nodes
            .iter()
            .map(|d| {
                let (file, line, pos) = &node_of[d].1;
                let r = paths
                    .binary_search(&file.as_str())
                    .expect("a canonical path is ranked");
                (*d, (u32::try_from(r).unwrap_or(u32::MAX), *line, *pos))
            })
            .collect();
        let start = |d: u32| starts[&d];
        let mut index: HashMap<usize, usize> = HashMap::new();
        let mut members: Vec<Vec<u32>> = Vec::new();
        for (i, d) in nodes.iter().enumerate() {
            let next = index.len();
            let g = *index.entry(comp[i]).or_insert(next);
            if g == members.len() {
                members.push(Vec::new());
            }
            members[g].push(*d);
            self.walk.group.insert(*d, g);
        }
        for m in &mut members {
            m.sort_by_key(|d| start(*d));
        }
        let mut succ: Vec<Vec<usize>> = vec![Vec::new(); members.len()];
        for (i, out) in edges.iter().enumerate() {
            let g = index[&comp[i]];
            for &j in out {
                let h = index[&comp[j]];
                if h != g && !succ[g].contains(&h) {
                    succ[g].push(h);
                }
            }
        }
        for s in &mut succ {
            s.sort_by_key(|h| start(members[*h][0]));
        }
        self.walk.members = members;
        self.walk.succ = succ;
        self.walk.start = starts;
    }

    /// The first unread body to read before body `d`: depth first over the groups `d`'s group
    /// reaches, a group after the groups it reaches and its members in source order; then a
    /// member of `d`'s own group above `d`.  A group whose bodies are all read is not entered:
    /// what it reaches was read before it.
    fn walk_first(&self, d: u32) -> Option<u32> {
        let unread = |g: usize| {
            self.walk.members[g]
                .iter()
                .any(|m| !self.walk.read.contains(m))
        };
        let own = self.walk.group[&d];
        let mut seen = vec![false; self.walk.members.len()];
        seen[own] = true;
        let mut call: Vec<(usize, usize)> = vec![(own, 0)];
        while let Some(&(g, k)) = call.last() {
            if let Some(&h) = self.walk.succ[g].get(k) {
                call.last_mut().expect("a frame").1 += 1;
                if !seen[h] && unread(h) {
                    seen[h] = true;
                    call.push((h, 0));
                }
                continue;
            }
            call.pop();
            if g != own
                && let Some(&m) = self.walk.members[g]
                    .iter()
                    .find(|m| !self.walk.read.contains(*m))
            {
                return Some(m);
            }
        }
        // By file, then line and column, as the members are kept: a group can span files that use
        // each other, and a line of one file says nothing of where a line of another stands.
        let start = &self.walk.start;
        self.walk.members[own]
            .iter()
            .copied()
            .find(|m| *m != d && !self.walk.read.contains(m) && start[m] < start[&d])
    }

    /// At the top of the body sweep's item loop: `true` when the cursor moved — over a body
    /// already read ahead, or to the first unread body the walk puts before this one.
    pub(super) fn walk_ahead(&mut self) -> bool {
        let final_walk = !self.first_pass && Self::walks_final_in_mention_order();
        if !(self.sweeping_bodies() || final_walk) || self.walk.group.is_empty() {
            return false;
        }
        let at = *self.lexer.peek_pos();
        let Some(&d) = self.walk.at.get(&(self.data.source, at.line, at.pos)) else {
            return false;
        };
        let (_, _, end) = self.walk.items[&d];
        if self.walk.read.contains(&d) {
            // What is found after it sorts after what its own read found, as in source order.
            self.walk_item_key(at);
            // Stepped over as the body sweep steps over any other item: the end is where the
            // next token starts, or the end of the file, which is no token to resume at.  A
            // `pub` the `use` region took was this item's, never the next one's.
            self.pub_taken = false;
            self.skip_tokens(Some(end), None);
            return true;
        }
        if self.walk.back.is_none() {
            // The first unread body `d` needs, in this file or another — a file that `use`s
            // this one may be walked after it, while a body of it is what `d` calls
            // (`@FR-F-Order`).
            if let Some(e) = self.walk_first(d)
                && self.lexer.resume_at(self.walk.items[&e].1)
            {
                if crate::env_once!(std::env::var_os("LOFT_TRACE_WALK").is_some()) {
                    // A body of another file names both files: `walk <f> (<file>) before <g>
                    // (<file>)`.
                    let file = |d: u32| {
                        let at = &self.walk.items[&d].1;
                        at.file.rsplit('/').next().unwrap_or(&at.file).to_string()
                    };
                    let (fe, fd) = (file(e), file(d));
                    let (in_e, in_d) = if self.walk.items[&e].0 == self.walk.items[&d].0 {
                        (String::new(), String::new())
                    } else {
                        (format!(" ({fe})"), format!(" ({fd})"))
                    };
                    eprintln!(
                        "{} {}{in_e} before {}{in_d}",
                        if final_walk { "final" } else { "walk" },
                        self.data.def(e).name(),
                        self.data.def(d).name()
                    );
                }
                // A `pub` read before the loop belongs to the item the sweep is at, not to the
                // body read ahead.
                // So is the last line a marker was written for: the item the sweep goes back
                // to stands above the body read ahead, and its statements are marked again.
                self.walk.back = Some((
                    at,
                    std::mem::take(&mut self.pub_taken),
                    self.line,
                    self.data.source,
                ));
                let (e_source, e_at, _) = self.walk.items[&e];
                // Another file's lines are numbered from its own start: no line of it is
                // marked yet (`parse_file` starts each file at 0).
                if e_source != self.data.source {
                    self.line = 0;
                    // Its `use`s may lie below the one this pass stopped that file at, or the
                    // pass may not have reached the file at all: its qualifiers resolve by
                    // the header sweep's names.  Whether the file REACHES each library it
                    // names is checked after the pass (`@FR-F-Reach`).  The names are taken
                    // back on the way back, so that the file's own `use`, once the pass
                    // reaches it, still loads the library.
                    for (name, source) in &self.walk.uses {
                        if self.data.lend_use_name(name, *source) {
                            self.walk.lent.push(name.clone());
                        }
                    }
                }
                self.data.source = e_source;
                // A file's first definition starts after the `pub` its `use` region took, and
                // the record says it was taken: `resume_at` may stand before that `pub` (the
                // start of its line, stepped over here) or at the item, past it.  Read as a
                // `pub` item either way, the definitions its body makes — a lambda — are
                // published alike however the walk reached it (`@FR-F-Surface`, @PLN249's gate).
                if self
                    .walk
                    .pub_taken
                    .contains(&(e_source, e_at.line, e_at.pos))
                {
                    let _ = self.lexer.has_token("pub");
                    self.pub_taken = true;
                }
                return true;
            }
        }
        self.walk.read.insert(d);
        false
    }

    /// At the end of the body sweep's item loop: back to where the sweep was, after a body
    /// read ahead.
    pub(super) fn walk_back(&mut self) {
        if let Some((back, pub_taken, line, source)) = self.walk.back.take() {
            self.lexer.resume_at(back);
            self.pub_taken = pub_taken;
            self.line = line;
            self.data.source = source;
            for name in std::mem::take(&mut self.walk.lent) {
                self.data.take_back_use_name(&name);
            }
        }
    }
}
