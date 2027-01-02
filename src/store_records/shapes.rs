// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! The graph-set state (@PLN237 G0): a disjunction of small heap graphs carried beside the
//! records in every `State`, switched on by `LOFT_RECORDS_SHAPES=1` to compare its findings
//! with the records' own (`SHAPE` lines beside `RED`).
//!
//! One graph stands for a set of paths and says, together, what each tracked local names (a
//! node, null or unknown), what each node's reference slots name, and whether each node was
//! freed.  A join keeps the graphs of both sides instead of merging them, so facts about
//! several names hold on one path at once.  A node is told apart by the names that reach it,
//! not by its build site: a node no name reaches is dropped, as no cascade or read can reach it
//! again.  Past `CAP` graphs a state gives up (`Top`): no findings, both arms of every test.
//!
//! The records evaluate the program and decide which arms run; the graphs follow the same
//! walk through the hooks in `eval`, and refine each test by their own reading of it.

use super::{Run, SKey, State, guarded_rest_reports};
use crate::data::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// The most graphs one state keeps before it gives up.
const CAP: usize = 256;
/// The deepest slot chain a graph follows from a local; deeper targets are unknown.
const DEPTH: usize = 4;

/// The graph set runs beside the records wherever they run (`LOFT_OWN_ORACLE=check-records`,
/// `LOFT_LIFETIME_CHECK`, `LOFT_STORE_TABLE`); `LOFT_RECORDS_NO_SHAPES=1` turns it off.
pub(super) fn on() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_SHAPES").is_none()) || facts_on()
}

/// The stores' facts are gathered for each function's state (`store_records::store_facts`).
static FACTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// The stores' facts are gathered: for `store_records::store_facts`, or where
/// `LOFT_STORE_FACTS=<fn>` asks to print them (`STATE` lines).
pub(super) fn facts_on() -> bool {
    FACTS.load(std::sync::atomic::Ordering::Relaxed)
        || crate::env_once!(std::env::var_os("LOFT_STORE_FACTS").is_some())
}

pub(super) fn set_facts(on: bool) {
    FACTS.store(on, std::sync::atomic::Ordering::Relaxed);
}

/// A store as the facts name it: the site that made it, or the parameter whose store it is.
type StoryKey = (u32, u16);

/// What one store does in a function, over every path the graphs follow, in the source's
/// terms: the line that makes it, the source locals bound to it, the records whose slots hold
/// it, what it holds itself, where it ends and why, and whether the function hands it out.
/// The lowering's own temps never appear: a store one of them ends is named by the source
/// local that names it there, or by the store itself.
#[derive(Clone, Default)]
pub(super) struct Story {
    line: u32,
    /// The source locals that own it on some path (`Hold::Owns`).
    owners: BTreeSet<String>,
    /// The source locals that only view it on some path (`Hold::Views`).
    views: BTreeSet<String>,
    /// The source locals the own-or-borrow oracle cannot place (`Hold::Unknown`).
    unsure: BTreeSet<String>,
    /// The source locals the rules say own a copy (`@FR-B-Copy`) that the lowering shares
    /// with this store instead (`Hold::Elided`).
    elided: BTreeSet<String>,
    /// The lines of the walks that hold it while they run (`Function::is_walk_hold`,
    /// `@FR-I-Replace`): a `for` or a comprehension over the collection this store is.
    walks: BTreeSet<u32>,
    held_in: BTreeSet<String>,
    holds: BTreeSet<String>,
    ends: BTreeSet<(u32, String)>,
    returned: bool,
}

/// The local the graphs keep the value of the expression evaluated last in: set by every node
/// the walk evaluates (a local, null, a slot read, a call's answer), cleared at each
/// statement, read by a bind whose value is not a plain form (`x = if c { a } else { b }`).
pub(super) const RESULT: u16 = u16::MAX;

/// A node's freed state: not freed, freed, or freed on some of the paths a merged graph
/// stands for (`widen`).
const LIVE: u8 = 0;
const FREED: u8 = 1;
const MAYBE: u8 = 2;
/// Taken over by the closure a call answered (`Run::answer_keeps`): alive with that closure, and
/// not the frame's to release.
const KEPT: u8 = 3;

/// What a local or a slot names.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Tgt {
    Null,
    Node(u16),
    Unknown,
}

/// A store: the site that made it (`u32::MAX` unknown), whether it was freed, and what its
/// reference slots name (an unwritten slot is null).
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct Node {
    site: u32,
    /// `LIVE`, `FREED`, `KEPT`, or `MAYBE` (two graphs merged past the cap, `widen`).
    freed: u8,
    slots: BTreeMap<i32, Tgt>,
    /// The parameter whose store this is, the caller's (`u16::MAX`: a store this frame
    /// made or reached).  Two parameters' stores may be one; neither is ever the frame's.
    param: u16,
    /// A record a parameter's `reference<T>` slot names ([`Graph::param_slot`]): the
    /// caller's, but not the parameter's own record, so a guard that asks the parameter's
    /// store does not vouch for it.
    slot_of: bool,
    /// The type of the closure record a struct's fn field holds (`hosted.rs`), 0 for any other
    /// node.
    hosted: i32,
}

/// One heap graph: a local missing from `names` is unknown.  Two graphs are the same graph
/// when their locals and nodes are: `meta` is bookkeeping for the debugging output only.
#[derive(Clone, Debug, Default)]
pub(super) struct Graph {
    names: BTreeMap<u16, Tgt>,
    /// The value of each argument of the call being evaluated, by the argument's IR node:
    /// a call's answer reads them (`Run::shapes_answer`), and the call drops them.
    args: BTreeMap<usize, Tgt>,
    nodes: Vec<Node>,
    /// The walks running here (@PLN237 H4, `@FR-I-Replace`), by the local a walk reads its
    /// collection through — its hold (`Function::is_walk_hold`) or its iteration state: the
    /// collection's local, its node, and whether the collection was replaced since the walk
    /// began (a write-back through `&`, `OpReplaceKeyed` into it, its holder re-initialised).
    holds: BTreeMap<u16, (u16, Tgt, bool)>,
    meta: Meta,
}

/// What the debugging output tells about a graph (`LOFT_STORE_EXPLAIN`, `LOFT_STORE_TRACE`),
/// kept only there: per node a serial unique in the walk and the line that made it, per slot
/// the local written into it, and the events that built the graph — one path the code's
/// guards allow to reach it.
#[derive(Clone, Debug, Default)]
pub(super) struct Meta {
    born: BTreeMap<u16, (u32, u32)>,
    from: BTreeMap<(u16, i32), String>,
    path: Vec<(u32, bool, String)>,
    /// Per node, the source local that last let go of it (the stores' facts only), and whether
    /// by a rebind (`true`) or its scope's end: a store a temp frees after that ends by it
    /// (`Run::end_cause`).
    left: BTreeMap<u16, (u16, bool)>,
    /// Per local, how it holds what it names on this path (set at each bind).
    kind: BTreeMap<u16, Hold>,
    /// Per walk (`Graph::holds`), what replaced its collection and where.
    replaced: BTreeMap<u16, (u32, String)>,
}

/// How a local holds the store it names, in the RULES' terms.  A plain bind copies
/// (`@FR-B-Copy`): the local owns its value.  A struct-typed projection (`s = o.inner`,
/// `e = v[i]` of struct elements) and a `&` link are views (`@FR-B-View`, `@FR-B-Ref-Intro`): they
/// name the container's store.  A fn-ref holds its record (`@FR-L-CapKeep`: every name of a
/// record holds it).  Where the lowering binds the local to its source's store although the
/// rules say it owns a copy, the copy is elided (`Elided`): sound only while nothing writes
/// through either name or disturbs the store.  `Unknown`: the own-or-borrow oracle
/// (`@FR-O-Oracle`) cannot say what the value is.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) enum Hold {
    Owns,
    Views,
    Elided,
    Unknown,
}

impl PartialEq for Graph {
    fn eq(&self, other: &Self) -> bool {
        self.names == other.names
            && self.args == other.args
            && self.nodes == other.nodes
            && self.holds == other.holds
    }
}

impl Eq for Graph {}

impl PartialOrd for Graph {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Graph {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (&self.names, &self.args, &self.nodes, &self.holds).cmp(&(
            &other.names,
            &other.args,
            &other.nodes,
            &other.holds,
        ))
    }
}

/// The graph set's part of one function's walk: its findings per kind and line, whether a
/// state gave up, the most graphs one state held, and the arms the records rule out where a
/// graph runs (`Run::shapes_shadow`).
#[derive(Clone, Default)]
pub(super) struct ShapeRun {
    pub(super) findings: BTreeMap<(&'static str, u32), String>,
    pub(super) top: bool,
    pub(super) max: usize,
    pub(super) shadowed: usize,
    /// The debugging output is on for this function (`explain`).
    pub(super) explain: bool,
    /// The local the free or read being evaluated is of (`event`), for the veto (@PLN237 H2).
    pub(super) subject: Option<String>,
    /// Per line and local: whether every graph knew its target at each free or read of it
    /// there (a store or null, never unknown or maybe freed).
    pub(super) events: BTreeMap<(u32, String), bool>,
    /// The forget count when the walk started (`FORGETS`): the walk forgot a local if it moved.
    pub(super) forgets_at: usize,
    /// The parameters the records say an `OpFreeRef`'s local may name, read before the free
    /// (`Run::shapes_pre_free`).
    pub(super) free_params: BTreeSet<u16>,
    /// The locals that name a store and never own it (`read_beside_wrapper::second_names`).
    beside: std::cell::OnceCell<crate::fxhash::FxHashSet<u16>>,
    /// How deep the blocks being evaluated nest (`shapes_level_enter`).
    level: u16,
    /// Where a state first gave up: its line, and whether inside an arm the records rule out.
    pub(super) top_at: Option<(u32, bool)>,
    /// The walk is a throwaway copy for an arm the records rule out (`shapes_shadow`).
    in_shadow: bool,
    /// Per finding, the graph and path it fired on (`explain` only).
    pub(super) witness: BTreeMap<(&'static str, u32), String>,
    serial: std::cell::Cell<u32>,
    /// The leak evidence (@PLN237 H3b), per site: a store the graphs let go live (no name,
    /// argument or slot reaches it any more), and one live at an exit that the answer and the
    /// parameters do not reach (`unsure` where an unknown target could be it).
    pub(super) lost: BTreeSet<u32>,
    pub(super) exit_live: BTreeSet<u32>,
    pub(super) exit_unsure: BTreeSet<u32>,
    /// The sites the graphs made a store of (`mint`).
    seen: std::cell::RefCell<BTreeSet<u32>>,
    /// Each store's facts (`facts_on` only).
    pub(super) story: BTreeMap<StoryKey, Story>,
    /// The line each site first made a store at, for the facts (`mint` sees the walk only
    /// through a shared borrow).
    minted: std::cell::RefCell<BTreeMap<u32, u32>>,
}

impl ShapeRun {
    /// The graph set's part of the walk of function `name`: the debugging output is on where
    /// `LOFT_STORE_EXPLAIN` or `LOFT_STORE_TRACE` names it.
    pub(super) fn for_fn(name: &str) -> ShapeRun {
        ShapeRun {
            explain: on() && (explain(name) || super::traced(name)),
            forgets_at: FORGETS.load(std::sync::atomic::Ordering::Relaxed),
            ..ShapeRun::default()
        }
    }

    /// The walk forgot a local past the cap (`widen`): its silence says less.
    pub(super) fn forgot(&self) -> bool {
        FORGETS.load(std::sync::atomic::Ordering::Relaxed) != self.forgets_at
    }

    /// Whether the graphs may veto a records leak of a store of `site` (@PLN237 H3b): they
    /// followed the whole function, made stores of that site, and never let one go live — at
    /// a rebind, a scope end or an exit — or lost sight of it.  `LOFT_RECORDS_NO_VETO=1` and
    /// `LOFT_RECORDS_NO_LEAK_VETO=1` veto none.
    pub(super) fn vetoes_leak(&self, site: u32) -> bool {
        !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_VETO").is_some())
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_LEAK_VETO").is_some())
            && !self.top
            && !self.forgot()
            && self.seen.borrow().contains(&site)
            && !self.lost.contains(&site)
            && !self.exit_live.contains(&site)
            && !self.exit_unsure.contains(&site)
    }

    /// Why the graphs do not veto a records leak of `site` (`vetoes_leak`), for the debugging
    /// output; `None` where they do.
    pub(super) fn leak_kept_by(&self, site: u32) -> Option<&'static str> {
        if self.top {
            Some("the graphs gave up")
        } else if self.forgot() {
            Some("the graphs forgot a local")
        } else if !self.seen.borrow().contains(&site) {
            Some("the graphs made no store of the site")
        } else if self.lost.contains(&site) {
            Some("a graph let a store of the site go live")
        } else if self.exit_live.contains(&site) {
            Some("a graph reaches an exit with a store of the site live")
        } else if self.exit_unsure.contains(&site) {
            Some("a graph reaches an exit with a store of the site live, maybe handed out")
        } else {
            None
        }
    }

    /// Whether the graphs may veto a records finding of `kind` about local `name` at `line`
    /// (@PLN237 H2): they followed the whole function, saw a free or read of that local at
    /// that line with every graph knowing its target, and found nothing at that line.
    /// `LOFT_RECORDS_NO_VETO=1` vetoes none.
    pub(super) fn vetoes(&self, kind: &str, name: &str, line: u32) -> bool {
        !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_VETO").is_some())
            && matches!(
                kind,
                "use-after-end" | "re-free" | "double-end" | "wrong-end"
            )
            && !self.top
            && !self.forgot()
            && self.events.get(&(line, name.to_string())) == Some(&true)
            && !self.findings.keys().any(|(_, l)| *l == line)
    }
}

/// How many times a graph set forgot a local past the cap (`widen`).
static FORGETS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What the records let a local name (`Run::shapes_bind`): the sites of its stores, `None`
/// where they cannot say, and the parameters whose store (or one of its slots) it may be.
struct Allowed {
    sites: Option<BTreeSet<u32>>,
    params: BTreeSet<u16>,
}

impl Allowed {
    fn of(pts: &super::Pts) -> Allowed {
        let sites = (!pts.contains(&super::Pt::Unknown)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_REDUCE").is_some()))
        .then(|| Run::stores_of(pts).iter().map(|k| k.site).collect());
        let params = pts
            .iter()
            .filter_map(|p| match p {
                super::Pt::Param(q) | super::Pt::Slot(q, _) => Some(*q),
                _ => None,
            })
            .collect();
        Allowed { sites, params }
    }

    /// The reduced product: a graph never binds the local to a node the records rule out.
    fn reduce(&self, g: &Graph, t: Tgt) -> Tgt {
        let (Tgt::Node(n), Some(sites)) = (t, &self.sites) else {
            return t;
        };
        let node = &g.nodes[n as usize];
        // The records name the struct's store where a field's closure record is read.
        if node.hosted != 0 {
            return t;
        }
        if (node.site != u32::MAX && !sites.contains(&node.site))
            || (node.param != u16::MAX && !self.params.contains(&node.param))
        {
            Tgt::Unknown
        } else {
            t
        }
    }
}

/// The parameter a points-to set names alone (null aside it makes it not alone).
pub(super) fn param_alone(pts: &super::Pts) -> Option<u16> {
    match pts.iter().collect::<Vec<_>>()[..] {
        [super::Pt::Param(p)] => Some(*p),
        _ => None,
    }
}

/// `LOFT_RECORDS_SHAPES_NO_PARAM_ENDS=1`: a free of a parameter's store is no finding.
fn params_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_PARAM_ENDS").is_some())
}

/// `LOFT_RECORDS_SHAPES_NO_DISPLACED=1`: a reassignment frees nothing in the graphs (the
/// lowering's displaced free, `Run::shapes_displaced`, `DisplacedFree::Stash`).
fn displaced_off() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_DISPLACED").is_some())
}

/// `LOFT_STORE_EXPLAIN=<fn>`: the functions whose graph findings print the path that reaches
/// them (as `LOFT_STORE_TRACE` does too).
pub(super) fn explain(name: &str) -> bool {
    static ON: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ON.get_or_init(|| std::env::var("LOFT_STORE_EXPLAIN").ok())
        .as_deref()
        .is_some_and(|f| name.contains(f))
}

/// The graph set of a state.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub(super) enum Shapes {
    #[default]
    Off,
    Top,
    Set(BTreeSet<Graph>),
}

/// The graphs with the value register cleared: an arm starts with no value of its own.
pub(super) fn cleared(sh: Shapes) -> Shapes {
    match sh {
        Shapes::Set(gs) => Shapes::from_graphs(gs.into_iter().map(|mut g| {
            g.names.remove(&RESULT);
            g
        })),
        other => other,
    }
}

impl Graph {
    pub(super) fn get_pub(&self, x: u16) -> Tgt {
        self.get(x)
    }

    /// The names of `keys` this graph holds name nothing now.
    fn empty_names(&mut self, keys: &[u16]) {
        for k in keys {
            if let Some(held) = self.names.get_mut(k) {
                *held = Tgt::Null;
            }
        }
    }

    fn get(&self, x: u16) -> Tgt {
        self.names.get(&x).copied().unwrap_or(Tgt::Unknown)
    }

    fn add(&mut self, site: u32) -> Tgt {
        self.nodes.push(Node {
            site,
            freed: LIVE,
            slots: BTreeMap::new(),
            param: u16::MAX,
            slot_of: false,
            hosted: 0,
        });
        Tgt::Node(u16::try_from(self.nodes.len() - 1).unwrap_or(u16::MAX))
    }

    /// Does a local other than `x` name the store `t`?
    fn shared_name(&self, x: u16, t: Tgt) -> bool {
        matches!(t, Tgt::Node(_))
            && self
                .names
                .iter()
                .any(|(&y, &n)| y != x && y != RESULT && n == t)
    }

    /// `@FR-O-Borrow` — slot `off` of `t`, where `t` is a parameter's record and the slot is
    /// unwritten here: the record it names is the caller's, never null, so it is made a node
    /// of that parameter on first read.  Any other unwritten slot stays null (`slot`).
    fn param_slot(&mut self, t: Tgt, off: i32) {
        let Tgt::Node(n) = t else { return };
        let Some(node) = self.nodes.get(n as usize) else {
            return;
        };
        if node.param == u16::MAX || node.slots.contains_key(&off) {
            return;
        }
        let param = node.param;
        self.nodes.push(Node {
            site: u32::MAX,
            freed: LIVE,
            slots: BTreeMap::new(),
            param,
            slot_of: true,
            hosted: 0,
        });
        let made = Tgt::Node(u16::try_from(self.nodes.len() - 1).unwrap_or(u16::MAX));
        self.nodes[n as usize].slots.insert(off, made);
    }

    /// The closure records the fields of struct `t` hold.
    fn hosted_by(&self, t: Tgt) -> Vec<Tgt> {
        let Tgt::Node(n) = t else { return Vec::new() };
        self.nodes[n as usize]
            .slots
            .iter()
            .filter(|(off, _)| super::hosted::is_hosted_slot(**off))
            .map(|(_, t)| *t)
            .collect()
    }

    fn slot(&self, t: Tgt, off: i32) -> Tgt {
        match t {
            Tgt::Node(n) => self.nodes[n as usize]
                .slots
                .get(&off)
                .copied()
                .unwrap_or(Tgt::Null),
            // A record that was never built has no slot: the read answers null (`@FR-H-ReadNull`).
            Tgt::Null => Tgt::Null,
            Tgt::Unknown => Tgt::Unknown,
        }
    }

    /// Slot `off` of `t` where a write here set it.
    pub(super) fn written_slot(&self, t: Tgt, off: i32) -> Option<Tgt> {
        match t {
            Tgt::Node(n) => self.nodes[n as usize].slots.get(&off).copied(),
            _ => None,
        }
    }

    /// A new closure record of type `tp`, held by struct `host` in field slot `off`.
    pub(super) fn host(&mut self, host: Tgt, off: i32, tp: i32) -> Tgt {
        let made = self.add(u32::MAX);
        if let Some(n) = self.node(made) {
            n.hosted = tp;
        }
        if let Some(n) = self.node(host) {
            n.slots.insert(off, made);
        }
        made
    }

    fn node(&mut self, t: Tgt) -> Option<&mut Node> {
        match t {
            Tgt::Node(n) => self.nodes.get_mut(n as usize),
            _ => None,
        }
    }

    fn freed(&self, t: Tgt) -> bool {
        matches!(t, Tgt::Node(n) if self.nodes[n as usize].freed == FREED)
    }

    /// The canonical form: nodes numbered breadth-first from the locals in order, then by slot
    /// offset; a node no local reaches is dropped, one deeper than `DEPTH` is unknown.  Two
    /// graphs that differ only in node numbering get one form.
    /// The nodes reachable from `roots` through slots, at any depth.
    fn reach(&self, roots: impl Iterator<Item = Tgt>) -> BTreeSet<u16> {
        let mut seen = BTreeSet::new();
        let mut todo: Vec<Tgt> = roots.collect();
        while let Some(t) = todo.pop() {
            if let Tgt::Node(n) = t
                && seen.insert(n)
            {
                todo.extend(self.nodes[n as usize].slots.values().copied());
            }
        }
        seen
    }

    /// Whether an unknown target is reachable from `roots` through slots.
    fn reaches_unknown(&self, roots: impl Iterator<Item = Tgt>) -> bool {
        let roots: Vec<Tgt> = roots.collect();
        roots.contains(&Tgt::Unknown)
            || self.reach(roots.into_iter()).iter().any(|n| {
                self.nodes[*n as usize]
                    .slots
                    .values()
                    .any(|t| *t == Tgt::Unknown)
            })
    }

    fn canon(&self) -> Graph {
        let mut map: Vec<Option<u16>> = vec![None; self.nodes.len()];
        let mut order: Vec<(usize, usize)> = Vec::new();
        let mut visit = |t: Tgt, depth: usize, order: &mut Vec<(usize, usize)>| {
            if let Tgt::Node(n) = t
                && map[n as usize].is_none()
                && depth <= DEPTH
            {
                map[n as usize] = u16::try_from(order.len()).ok();
                order.push((n as usize, depth));
            }
        };
        for t in self
            .names
            .values()
            .chain(self.args.values())
            .chain(self.holds.values().map(|(_, t, _)| t))
        {
            visit(*t, 0, &mut order);
        }
        let mut i = 0;
        while i < order.len() {
            let (n, depth) = order[i];
            for t in self.nodes[n].slots.values() {
                visit(*t, depth + 1, &mut order);
            }
            i += 1;
        }
        let tr = |t: Tgt| match t {
            Tgt::Node(n) => map[n as usize].map_or(Tgt::Unknown, Tgt::Node),
            other => other,
        };
        let key = |n: u16| map.get(n as usize).copied().flatten();
        let meta = Meta {
            born: self
                .meta
                .born
                .iter()
                .filter_map(|(n, b)| key(*n).map(|m| (m, *b)))
                .collect(),
            from: self
                .meta
                .from
                .iter()
                .filter_map(|((n, o), f)| key(*n).map(|m| ((m, *o), f.clone())))
                .collect(),
            path: self.meta.path.clone(),
            left: self
                .meta
                .left
                .iter()
                .filter_map(|(n, x)| key(*n).map(|m| (m, *x)))
                .collect(),
            kind: self.meta.kind.clone(),
            replaced: self.meta.replaced.clone(),
        };
        Graph {
            meta,
            // A local missing is unknown: an unknown entry is dropped, so the two read as one.
            names: self
                .names
                .iter()
                .map(|(k, t)| (*k, tr(*t)))
                .filter(|(_, t)| *t != Tgt::Unknown)
                .collect(),
            args: self
                .args
                .iter()
                .map(|(k, t)| (*k, tr(*t)))
                .filter(|(_, t)| *t != Tgt::Unknown)
                .collect(),
            holds: self
                .holds
                .iter()
                .map(|(k, (c, t, r))| (*k, (*c, tr(*t), *r)))
                .filter(|(_, (_, t, _))| matches!(t, Tgt::Node(_)))
                .collect(),
            nodes: order
                .iter()
                .map(|(n, _)| {
                    let old = &self.nodes[*n];
                    Node {
                        site: old.site,
                        freed: old.freed,
                        param: old.param,
                        slot_of: old.slot_of,
                        hosted: old.hosted,
                        slots: old.slots.iter().map(|(o, t)| (*o, tr(*t))).collect(),
                    }
                })
                .collect(),
        }
    }
}

impl Shapes {
    /// The state at a function's start: one graph that knows nothing yet.
    pub(super) fn start(def_body: &crate::data::Body) -> Shapes {
        if !on() {
            return Shapes::Off;
        }
        // Each reference parameter names the caller's store: a node of its own.  A struct-enum
        // is a record as a struct is (`Enum(_, true, _)`): without its node a promoted buffer
        // of one was unknown, so its entry witness was too, and the identity test guarding the
        // buffer's free kept an arm no run takes.
        let mut g = Graph::default();
        for p in def_body.variables.arguments() {
            if matches!(
                def_body.variables.tp(p),
                crate::data::Type::Reference(..)
                    | crate::data::Type::Vector(..)
                    | crate::data::Type::Optional(..)
                    | crate::data::Type::Enum(_, true, _)
            ) {
                let t = g.add(u32::MAX);
                if let Tgt::Node(n) = t {
                    g.nodes[n as usize].param = p;
                }
                g.names.insert(p, t);
            }
        }
        Shapes::Set([g].into())
    }

    /// A moved variant's parameter `p` (`Run::own_moved_params`): its node is a store this
    /// frame owns, made at `site`, not the caller's.
    pub(super) fn own_param(&mut self, p: u16, site: u32) {
        if let Shapes::Set(gs) = self {
            *self = Self::from_graphs(std::mem::take(gs).into_iter().map(|mut g| {
                if let Tgt::Node(n) = g.get(p) {
                    g.nodes[n as usize].param = u16::MAX;
                    g.nodes[n as usize].site = site;
                }
                g
            }));
        }
    }

    pub(super) fn active(&self) -> bool {
        !matches!(self, Shapes::Off)
    }

    pub(super) fn has_graphs(&self) -> bool {
        match self {
            Shapes::Set(gs) => !gs.is_empty(),
            Shapes::Top => true,
            Shapes::Off => false,
        }
    }

    fn from_graphs(gs: impl IntoIterator<Item = Graph>) -> Shapes {
        let mut out = BTreeSet::new();
        for g in gs {
            out.insert(g.canon());
            if out.len() > 2 * CAP {
                out = widen(out);
                if out.len() > 2 * CAP {
                    return Shapes::Top;
                }
            }
        }
        if out.len() > CAP {
            out = widen(out);
            if out.len() > CAP {
                return Shapes::Top;
            }
        }
        Shapes::Set(out)
    }
}

/// The graph set at a join: both sides' graphs.
pub(super) fn join(a: &Shapes, b: &Shapes) -> Shapes {
    match (a, b) {
        (Shapes::Off, x) | (x, Shapes::Off) => x.clone(),
        (Shapes::Top, _) | (_, Shapes::Top) => Shapes::Top,
        (Shapes::Set(x), Shapes::Set(y)) => {
            if x.len() + y.len() > CAP {
                return Shapes::from_graphs(x.iter().chain(y).cloned());
            }
            Shapes::Set(x.union(y).cloned().collect())
        }
    }
}

/// Past the cap: graphs that differ only in which nodes are freed merge into one whose
/// differing nodes are `MAYBE` freed — a finding needs a node certainly freed, so the merge
/// loses one, never adds one.  `LOFT_RECORDS_SHAPES_NO_WIDEN=1` gives up instead.
fn widen(gs: BTreeSet<Graph>) -> BTreeSet<Graph> {
    if crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_WIDEN").is_some()) {
        return gs;
    }
    let mut groups: BTreeMap<Graph, Graph> = BTreeMap::new();
    for g in gs {
        let mut key = g.clone();
        for n in &mut key.nodes {
            n.freed = LIVE;
        }
        match groups.get_mut(&key) {
            Some(m) => {
                for (a, b) in m.nodes.iter_mut().zip(&g.nodes) {
                    if a.freed != b.freed {
                        a.freed = MAYBE;
                    }
                }
            }
            None => {
                groups.insert(key, g);
            }
        }
    }
    let mut out: BTreeSet<Graph> = groups.into_values().collect();
    // Still past the cap: forget, one at a time, the local whose loss merges the most graphs
    // (an unknown local draws no finding: findings go, none come).
    // `LOFT_RECORDS_SHAPES_NO_FORGET=1` gives up instead.
    if crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_FORGET").is_some()) {
        return out;
    }
    while out.len() > CAP {
        let keys: BTreeSet<u16> = out.iter().flat_map(|g| g.names.keys().copied()).collect();
        let forget = |gs: &BTreeSet<Graph>, k: u16| -> BTreeSet<Graph> {
            gs.iter()
                .map(|g| {
                    let mut h = g.clone();
                    h.names.remove(&k);
                    h.canon()
                })
                .collect()
        };
        let best = keys.iter().map(|k| (forget(&out, *k).len(), *k)).min();
        match best {
            Some((n, k)) if n < out.len() => {
                FORGETS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                out = forget(&out, k);
            }
            _ => break,
        }
    }
    out
}

/// `LOFT_RECORDS_NO_HOSTED_ANSWER=1`: the graphs do not follow a struct that is answered into the
/// closure records its fn fields hold (`Run::shapes_return`).
fn hosted_answer_followed() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_HOSTED_ANSWER").is_none())
}

/// `LOFT_RECORDS_NO_HOSTED_SLOT=1` — a slot read through a struct's field
/// (`OpGetDbRef(OpRefFromChildRec(…), off)`) is unknown, so a test of it walks both arms.
fn hosted_slot_reads() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_HOSTED_SLOT").is_none())
}

/// Whether two targets name one store: `None` where the graph cannot say.
/// `LOFT_RECORDS_NO_PARAM_SLOT=1`: a parameter's unwritten `reference<T>` slot reads as null,
/// as a frame's own record's does (the records' bisect switch for `Graph::param_slot`).
fn param_slots() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_PARAM_SLOT").is_none())
}

fn same(graph: &Graph, left: Tgt, right: Tgt) -> Option<bool> {
    match (left, right) {
        (Tgt::Unknown, _) | (_, Tgt::Unknown) => None,
        // Two parameters' stores may be one store.
        (Tgt::Node(one), Tgt::Node(other))
            if one != other
                && graph.nodes[one as usize].param != u16::MAX
                && graph.nodes[other as usize].param != u16::MAX =>
        {
            None
        }
        _ => Some(left == right),
    }
}

impl Run<'_> {
    fn op_name(&self, d: u32) -> &str {
        if (d as usize) < self.data.definitions.len() {
            self.data.def(d).name()
        } else {
            ""
        }
    }

    fn shape_find(&mut self, kind: &'static str, detail: String) {
        self.shape
            .findings
            .entry((kind, self.line))
            .or_insert(detail);
    }

    /// Whether two operands name one store in `g`, as `same`, and: a parameter the graph knows
    /// nothing of is the caller's store, never one of this frame's nodes (every node is made
    /// here), so it is distinct from any node.
    fn same_ops(&self, graph: &Graph, lhs: &Value, rhs: &Value) -> Option<bool> {
        let (left, right) = (self.operand(graph, lhs), self.operand(graph, rhs));
        let param = |op: &Value, target: Tgt| {
            target == Tgt::Unknown
                && matches!(op.unspan(), Value::Var(p) if self.params.contains(p))
        };
        match (left, right) {
            (Tgt::Node(_), _) if param(rhs, right) => Some(false),
            (_, Tgt::Node(_)) if param(lhs, left) => Some(false),
            _ => same(graph, left, right),
        }
    }

    /// What an operand names in `g`: a local, a fn-ref's closure, a record's slot, null.
    #[expect(clippy::many_single_char_names, reason = "the IR's own short names")]
    pub(super) fn operand(&self, g: &Graph, v: &Value) -> Tgt {
        match v.unspan() {
            // A value block as a call's argument (a null check's `{#ncr _ncr_1 = t.0; …;
            // _ncr_1}`): what it answered when the argument was evaluated (`shapes_arg`), where
            // its own locals are gone.
            Value::Block(_) => g
                .args
                .get(&(std::ptr::from_ref(v) as usize))
                .copied()
                .unwrap_or(Tgt::Unknown),
            Value::Var(x) => g.get(*x),
            Value::TupleGet(t, i) => super::member_key(*t, *i).map_or(Tgt::Unknown, |k| g.get(k)),
            Value::Null => Tgt::Null,
            Value::Call(d, a) => match self.op_name(*d) {
                "OpNullRefSentinel" => Tgt::Null,
                "OpFnRefClosure" | "OpRefAlias" => {
                    a.first().map_or(Tgt::Unknown, |x| self.operand(g, x))
                }
                "OpGetDbRef" => {
                    match (a.first().map(Value::unspan), Self::const_offset(a.get(1))) {
                        (Some(Value::Var(r)), Some(off)) => g.slot(g.get(*r), off),
                        // A slot of the closure record a struct's field holds.
                        (Some(r @ Value::Call(..)), Some(off)) if hosted_slot_reads() => {
                            g.slot(self.hosted_record(g, r), off)
                        }
                        _ => Tgt::Unknown,
                    }
                }
                "OpRefFromChildRec" => self.hosted_record(g, v),
                _ => Tgt::Unknown,
            },
            _ => Tgt::Unknown,
        }
    }

    /// Record what the graphs gave up on and their largest count.
    fn shapes_note(&mut self, st: &State) {
        match &st.shapes {
            Shapes::Top => {
                self.shape.top = true;
                if self.shape.top_at.is_none() {
                    self.shape.top_at = Some((self.line, self.shape.in_shadow));
                }
            }
            Shapes::Set(gs) => self.shape.max = self.shape.max.max(gs.len()),
            Shapes::Off => {}
        }
    }

    /// Apply `f` to each graph of the state.
    fn shapes_map(&mut self, st: &mut State, mut f: impl FnMut(&mut Self, Graph) -> Vec<Graph>) {
        let Shapes::Set(gs) = std::mem::take(&mut st.shapes) else {
            return;
        };
        // Each node a record's slot held before the statement, by the output graph: `f` keeps
        // the node numbers of the graph it reads, only adding nodes.
        let mut out = Vec::new();
        let mut held: Vec<BTreeSet<u16>> = Vec::new();
        let def_body = self.data.body(self.d_nr);
        let beside = self.shape.beside.get_or_init(|| {
            crate::scopes::read_beside_wrapper::second_names(
                &def_body.code,
                &def_body.variables,
                self.data,
            )
        });
        // A name that owns nothing lets nothing go, whenever it is given another store.
        let beside = beside.clone();
        for g in gs {
            let mut in_slot: BTreeSet<u16> = g
                .nodes
                .iter()
                .flat_map(|n| n.slots.values())
                .filter_map(|t| match t {
                    Tgt::Node(m) => Some(*m),
                    _ => None,
                })
                .collect();
            in_slot.extend(beside.iter().filter_map(|v| match g.names.get(v) {
                Some(Tgt::Node(m)) => Some(*m),
                _ => None,
            }));
            let next = f(self, g);
            held.extend(std::iter::repeat_n(in_slot, next.len()));
            out.extend(next);
        }
        // loft#2835 — the records read a store a closure record captured on some path as the
        // record's wherever it lives on, so a later loop pass's store of the same site (an
        // older generation a record captured beside it), let go where no record took it, is no
        // records leak.  A graph that lets such a store go live
        // with no slot reaching it, and that no record's slot held before the statement (a
        // record rebuilt in place lets its old capture go by a free the graphs do not model),
        // shows the path: a leak (`LOFT_RECORDS_NO_CAPTURED_LOST=1`
        // leaves it to the records).
        let captured_lost =
            !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_CAPTURED_LOST").is_some())
                && !self.shape.in_shadow;
        let mut leaks: Vec<String> = Vec::new();
        for (g, held) in out.iter().zip(&held) {
            let reached = g.reach(g.names.values().chain(g.args.values()).copied());
            for n in Self::own_live(g) {
                let node = &g.nodes[n as usize];
                if captured_lost
                    && !reached.contains(&n)
                    && node.freed == LIVE
                    && !held.contains(&n)
                    && st
                        .stores
                        .iter()
                        .any(|(k, i)| k.site == node.site && k.older && !i.captured_by.is_empty())
                {
                    leaks.push(self.label(g, Tgt::Node(n)));
                }
                if !reached.contains(&n)
                    && self.shape.lost.insert(g.nodes[n as usize].site)
                    && self.shape.explain
                {
                    self.witness("lost", g);
                    let path = self
                        .shape
                        .witness
                        .get(&("lost", self.line))
                        .cloned()
                        .unwrap_or_default();
                    eprintln!(
                        "    line {}: {} is let go live{path}",
                        self.line,
                        self.label(g, Tgt::Node(n)),
                    );
                }
            }
        }
        for what in leaks {
            self.shape_find(
                "leak",
                format!(
                    "{what} is let go live on a path where no closure record holds it, though \
                     a record captured a store of its site on another"
                ),
            );
        }
        st.shapes = Shapes::from_graphs(out);
        self.shapes_note(st);
    }

    /// The members the bind `x = null` of a tuple empties (`Run::empty_members`).
    fn emptied_members(&self, x: u16, tail: &Value) -> Vec<u16> {
        let tuple = matches!(
            self.data.body(self.d_nr).variables.tp(x).base(),
            crate::data::Type::Tuple(_)
        );
        if tuple && matches!(tail, Value::Null) {
            super::member_keys(x).collect()
        } else {
            Vec::new()
        }
    }

    /// A read of a parameter's `reference<T>` slot (`OpGetDbRef(p, off)`): the parameter and the
    /// offset.  The record it names is made a node before a bind reads it (`Graph::param_slot`).
    fn param_slot_read(&self, tail: &Value) -> Option<(u16, i32)> {
        let Value::Call(d, a) = tail else {
            return None;
        };
        if *d != self.ops.get_dbref || !param_slots() {
            return None;
        }
        match (a.first().map(Value::unspan), Self::const_offset(a.get(1))) {
            (Some(Value::Var(r)), Some(off)) => Some((*r, off)),
            _ => None,
        }
    }

    /// Is `node` a null written to a keyed local, which empties the store the local holds
    /// (`ReArm::KeyedNull`)?  The local goes on naming that store, as the records read it.
    /// `LOFT_RECORDS_SHAPES_NO_KEYED_CLEAR=1` binds it to null, and a later free of the local is
    /// lost to the graphs.  A store another local names too was handed on (`t.0 = __kvb`); what
    /// kept it from being emptied is a test the graphs do not read (`OpVectorIsNull(t.0)`), so
    /// there the local is bound to null (`Graph::shared_name`).
    fn clears_in_place(&self, node: &Value) -> bool {
        self.rebinds
            .get(&(std::ptr::from_ref(node) as usize))
            .is_some_and(|rb| rb.arm == crate::bind_lowering::ReArm::KeyedNull)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_KEYED_CLEAR").is_some())
    }

    /// `x = val` (the bind `node`), after the records bound it.  A store the records minted AT
    /// this bind — a copy the lowering makes (`c = a` of a value struct), or the answer of the
    /// call the value is — is a new node, whatever the value's form; a mint nested inside the
    /// value (a closure's record built in its block) is not this bind's.  `before`: the mint
    /// counts before the bind.
    pub(super) fn shapes_bind(
        &mut self,
        st: &mut State,
        node: &Value,
        x: u16,
        val: &Value,
        before: &BTreeMap<u32, u32>,
        alone_before: Option<u16>,
    ) {
        if !st.shapes.active() {
            return;
        }
        let mut tail = val.unspan();
        while let Value::Block(b) = tail {
            match b.operators.last() {
                Some(l) => tail = l.unspan(),
                None => break,
            }
        }
        // A store the records minted at this bind: at the bind itself (a copy the lowering
        // makes), or at the call the value is (its answer, read after the value register,
        // which carries a call's alternatives).
        let minted_at = |n: &Value| -> Option<u32> {
            let site = self
                .site_of
                .get(&(std::ptr::from_ref(n) as usize))
                .copied()?;
            Self::stores_of(&Self::pts(st, x))
                .into_iter()
                .find(|k| {
                    !k.older && k.site == site && st.mints.0.get(&k.site) != before.get(&k.site)
                })
                .map(|k| k.site)
        };
        let fresh = minted_at(node);
        // A join bind (`OpBindOrCopy`, `Run::join_bound`): it adopts the value's store where
        // that is not the witness's (`base`; `u16::MAX` none), and copies it where it is.
        let join_base = self.join_witness(node, x, val);
        let call_fresh = minted_at(val.unspan()).or_else(|| minted_at(tail));
        let is_fn = matches!(
            self.data.body(self.d_nr).variables.tp(x).base(),
            crate::data::Type::Function(..)
        );
        let (stash, plain) = self.stashed_free_of(st, node, x, val);
        let xname = self.var_name(x);
        // What the records let `x` name: a graph never binds it to a node of a site they rule
        // out (the two analyses' reduced product; `LOFT_RECORDS_SHAPES_NO_REDUCE=1` skips it).
        let bound_pts = Self::pts(st, x);
        let allowed = Allowed::of(&bound_pts);
        // The records judge a stashed free of a parameter's store only where the bound value
        // cannot be that store and nothing in it is unknown (`Run::stashed_free`).
        let alone_before = alone_before.filter(|p| {
            !bound_pts.contains(&super::Pt::Param(*p)) && !bound_pts.contains(&super::Pt::Unknown)
        });
        let (verdict, view_type) = self.bind_inputs(x, val, is_fn);
        // A call's fresh answer the records say may also be null (an optional answer, an
        // advance of an exhausted cursor — `@FR-G-Own`): each graph splits into one where `x`
        // names the new store and one where it is null, so a test of `x` reaches both arms.
        // `LOFT_RECORDS_SHAPES_NO_NULL_ANSWER=1` binds the store alone.
        let param_slot_read = self.param_slot_read(tail);
        let cleared_in_place = self.clears_in_place(node);
        let null_answer = bound_pts.contains(&super::Pt::Null)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_NULL_ANSWER").is_some());
        self.shapes_map(st, |run, g| {
            let absent = (null_answer && call_fresh.is_some()).then(|| (g.clone(), true));
            let mut out = Vec::new();
            for (mut g, null) in std::iter::once((g, false)).chain(absent) {
                if let Some((r, off)) = param_slot_read {
                    let base = g.get(r);
                    g.param_slot(base, off);
                }
                let Some(t) = run.bind_target(&mut g, fresh, join_base, val, is_fn, call_fresh, null)
                else {
                    continue;
                };
                let old = g.get(x);
                let t = if cleared_in_place && !g.shared_name(x, old) {
                    old
                } else {
                    t
                };
                let t = allowed.reduce(&g, t);
                let t = run.host_record(&mut g, val, t);
                // A parameter's store is released by the stashed free only where the records said
                // the local named it alone before the bind, as they judge it.
                if stash
                    && matches!(old, Tgt::Node(n) if g.nodes[n as usize].param == u16::MAX
                        || (Some(g.nodes[n as usize].param) == alone_before
                            && run.visible_param(g.nodes[n as usize].param)))
                    && matches!(t, Tgt::Node(_) | Tgt::Null)
                    && (old != t || plain)
                {
                    let cause = run.rebind_cause(&g, x);
                    run.shape.subject = Some(xname.clone());
                    run.shape_free(
                        &mut g,
                        old,
                        &format!("the stashed free of `{xname}`"),
                        &cause,
                    );
                    run.shape.subject = None;
                }
                g.names.insert(x, t);
                g.empty_names(&run.emptied_members(x, tail));
                g.names.remove(&RESULT);
                let minted_here = fresh.is_some()
                    || matches!((t, call_fresh), (Tgt::Node(n), Some(site)) if g.nodes[n as usize].site == site);
                let hold = run.bind_hold(&g, x, t, verdict, minted_here, view_type);
                g.meta.kind.insert(x, hold);
                run.facts_bind(&mut g, x, t, old);
                run.facts_walk(&g, x);
                if run.shape.explain {
                    let xn = run.var_name(x);
                    let main = run.source_local(x) && matches!(t, Tgt::Node(_));
                    run.note(&mut g, main, |run, g| {
                        format!("`{xn}` = {}", run.label(g, t))
                    });
                }
                out.push(g);
            }
            out
        });
    }

    /// Does the bind `node` (`x = val`) stash the old store and free it after the value
    /// (`DisplacedFree::Stash`, `Run::reassign`), and is that free plain?  A free that tests
    /// keeps the store where the value names it; a plain one (`ReBind::stash_distinct`) asks no
    /// question.  A graph's node can stand for several stores (a loop's mints at one site), so
    /// the plain free of the node the value names is taken only where the value can be the old
    /// store: it reads `x`, or `x` names a store the records' own stashed free ended
    /// (`Run::stashed_free`, which tells a loop's stores apart).
    fn stashed_free_of(&self, st: &State, node: &Value, x: u16, val: &Value) -> (bool, bool) {
        let rb = self.rebinds.get(&(std::ptr::from_ref(node) as usize));
        let stash = rb.is_some_and(|rb| {
            rb.free == crate::bind_lowering::DisplacedFree::Stash
                && rb.arm != crate::bind_lowering::ReArm::KeyedNull
        }) && !displaced_off();
        let plain = stash
            && rb.is_some_and(|rb| rb.stash_distinct)
            && (val.reads_var(x)
                || Self::stores_of(&Self::pts(st, x))
                    .iter()
                    .any(|k| st.stores.get(k).is_some_and(|i| i.has(super::ENDED))));
        (stash, plain)
    }

    /// The target a bind gives its local in `g`: the store minted at the bind, the join's
    /// adopted store, or the value's.  In the `null` graph of a call's fresh answer
    /// (`shapes_bind`) it is null; `None` where that graph does not arise (the value is no
    /// such answer).
    #[expect(
        clippy::too_many_arguments,
        reason = "the bind's inputs, read once per graph"
    )]
    fn bind_target(
        &self,
        g: &mut Graph,
        fresh: Option<u32>,
        join_base: Option<u16>,
        val: &Value,
        is_fn: bool,
        call_fresh: Option<u32>,
        null: bool,
    ) -> Option<Tgt> {
        let adopted = match (join_base, g.get(RESULT)) {
            (Some(b), Tgt::Node(n))
                if b == u16::MAX || same(g, Tgt::Node(n), g.get(b)) == Some(false) =>
            {
                Some(Tgt::Node(n))
            }
            _ => None,
        };
        let t = match (fresh, adopted) {
            (Some(_), Some(t)) => t,
            (Some(site), None) => self.mint(g, site),
            (None, _) => match (self.rhs(g, val, is_fn), g.get(RESULT), call_fresh) {
                (Tgt::Unknown, Tgt::Unknown, Some(_)) if null => return Some(Tgt::Null),
                (Tgt::Unknown, Tgt::Unknown, Some(site)) => self.mint(g, site),
                (Tgt::Unknown, r, _) => r,
                (t, _, _) => t,
            },
        };
        (!null).then_some(t)
    }

    /// A reassignment whose lowering frees the old store before the value is built
    /// (`DisplacedFree::Pre`): freed in each graph where no witness (a projection's
    /// container, the buffer the call is handed) names that store.  A graph that cannot say
    /// keeps it.
    pub(super) fn shapes_displaced(&mut self, st: &mut State, x: u16, witnesses: &[u16]) {
        if !st.shapes.active() || displaced_off() {
            return;
        }
        let xname = self.var_name(x);
        // A parameter's store is freed here only where the records say `x` names it alone (as
        // they report it, `Run::end_only`): a nullable parameter or a buffer the callee fills
        // is kept.
        let param_alone = param_alone(&Self::pts(st, x));
        self.shape.subject = Some(xname.clone());
        self.shapes_map(st, |run, mut g| {
            let old = g.get(x);
            let kept = witnesses
                .iter()
                .any(|w| !matches!(same(&g, old, g.get(*w)), Some(false)))
                || matches!(old, Tgt::Node(n)
                    if g.nodes[n as usize].param != u16::MAX
                        && param_alone != Some(g.nodes[n as usize].param));
            if matches!(old, Tgt::Node(_)) && !kept {
                let cause = run.rebind_cause(&g, x);
                run.shape_free(
                    &mut g,
                    old,
                    &format!("the displaced free of `{xname}`"),
                    &cause,
                );
            }
            vec![g]
        });
        self.shape.subject = None;
    }

    /// `@FR-B-Ref-Write` — a whole write through the link `x` to the local `t` (`l = &e; l =
    /// Empty`), after the bind gave `x` its value: `t` names that value too, and where the
    /// write `releases` (`Run::link_write`), the store `t` named before is freed when the graphs
    /// know it is not the value's.  Read as a bind of the link alone, `t` kept naming its old
    /// store, so a read through a view of it after the write was judged clean and vetoed the
    /// records' finding.  `LOFT_RECORDS_SHAPES_NO_LINK_WRITE=1` leaves `t` as it was.
    pub(super) fn shapes_link_write(&mut self, st: &mut State, x: u16, t: u16, releases: bool) {
        if !st.shapes.active()
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_LINK_WRITE").is_some())
        {
            return;
        }
        let tname = self.var_name(t);
        self.shape.subject = Some(tname.clone());
        self.shapes_map(st, |run, mut g| {
            let old = g.get(t);
            let new = g.get(x);
            if releases && matches!(old, Tgt::Node(_)) && same(&g, old, new) == Some(false) {
                let cause = run.rebind_cause(&g, t);
                run.shape_free(
                    &mut g,
                    old,
                    &format!("the link write-back of `{tname}`"),
                    &cause,
                );
            }
            g.names.insert(t, new);
            vec![g]
        });
        self.shape.subject = None;
    }

    /// Block `scope` ended: its locals are dead, so the graphs forget them and the nodes only
    /// they reached go (two graphs that differ only in a dead temp are one).
    /// `LOFT_RECORDS_SHAPES_NO_SCOPE_END=1` keeps them.
    pub(super) fn shapes_scope_ends(&mut self, st: &mut State, scope: u16) {
        if !st.shapes.active()
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_SCOPE_END").is_some())
        {
            return;
        }
        let vars = &self.data.body(self.d_nr).variables;
        let dead: Vec<u16> = (0..vars.count())
            .filter(|&v| vars.scope(v) == scope && !self.params.contains(&v))
            .collect();
        if dead.is_empty() {
            return;
        }
        self.shapes_map(st, |run, mut g| {
            for v in &dead {
                if facts_on()
                    && run.source_local(*v)
                    && let Some(Tgt::Node(n)) = g.names.get(v).copied()
                {
                    g.meta.left.insert(n, (*v, false));
                }
                g.names.remove(v);
                g.holds.remove(v);
            }
            vec![g]
        });
    }

    /// `(G-Own)` — a yield handed the temps `handed` to the consumer
    /// (`coroutine_layout::yield_handed_temps`): the graphs forget them as the records do, so
    /// a later free of one of their names ends nothing the frame still holds.
    pub(super) fn shapes_forget(&mut self, st: &mut State, handed: &[u16]) {
        if !st.shapes.active() || handed.is_empty() {
            return;
        }
        self.shapes_map(st, |_, mut g| {
            for v in handed {
                g.names.remove(v);
                g.holds.remove(v);
            }
            vec![g]
        });
    }

    /// Before an `OpFreeRef(x)` the records run: the parameters they say `x` may name.
    pub(super) fn shapes_pre_free(&mut self, st: &State, d: u32, args: &[Value]) {
        if !st.shapes.active() || self.op_name(d) != "OpFreeRef" {
            return;
        }
        self.shape.free_params = Self::first_var(args, 0)
            .map(|x| {
                Self::pts(st, x)
                    .iter()
                    .filter_map(|p| match p {
                        super::Pt::Param(q) => Some(*q),
                        _ => None,
                    })
                    .collect()
            })
            .unwrap_or_default();
    }

    /// A parameter the source wrote and passes by value (`@FR-F-ParamHeap`): not a hidden
    /// buffer, not a `&` parameter — the one whose stashed free the records judge.
    pub(super) fn visible_param(&self, p: u16) -> bool {
        // The function's parameter attribute, as the records ask it too (`Run::stashed_free`).
        self.params.iter().position(|q| *q == p).is_some_and(|i| {
            self.data
                .def(self.d_nr)
                .attributes()
                .get(i)
                .is_some_and(|a| {
                    !a.hidden && !matches!(a.typedef.base(), crate::data::Type::RefVar(_))
                })
        })
    }

    /// A block starts: its level for the value it keeps across statements
    /// (`shapes_keep_value`).
    pub(super) fn shapes_level_enter(&mut self) -> u16 {
        self.shape.level += 1;
        self.shape.level
    }

    /// The slot a block at `level` keeps its value in, below the value register.
    fn kept_slot(level: u16) -> u16 {
        RESULT - level.min(4000)
    }

    /// Before a statement of the block at `level`: each graph keeps the block's value so far.
    pub(super) fn shapes_keep_value(&mut self, st: &mut State, level: u16) {
        if !st.shapes.active() {
            return;
        }
        let slot = Self::kept_slot(level);
        self.shapes_map(st, |_, mut g| {
            let t = g.get(RESULT);
            g.names.insert(slot, t);
            vec![g]
        });
    }

    /// After a statement that answers no value: the block's value is what it was before it.
    pub(super) fn shapes_restore_value(&mut self, st: &mut State, level: u16) {
        if !st.shapes.active() {
            return;
        }
        let slot = Self::kept_slot(level);
        self.shapes_map(st, |_, mut g| {
            let t = g.get(slot);
            g.names.insert(RESULT, t);
            vec![g]
        });
    }

    /// A block ends: its kept value goes.
    pub(super) fn shapes_level_leave(&mut self, st: Option<&mut State>, level: u16) {
        self.shape.level -= 1;
        let Some(st) = st else { return };
        if !st.shapes.active() {
            return;
        }
        let slot = Self::kept_slot(level);
        self.shapes_map(st, |_, mut g| {
            g.names.remove(&slot);
            vec![g]
        });
    }

    /// A tuple literal bound into tuple local `t`: each member takes its element's value (kept
    /// per graph as an argument's, `shapes_arg`).
    pub(super) fn shapes_tuple_members(&mut self, st: &mut State, t: u16, xs: &[Value]) {
        if !st.shapes.active() {
            return;
        }
        let keys: Vec<(u16, usize)> = xs
            .iter()
            .enumerate()
            .filter_map(|(i, x)| {
                let k = u16::try_from(i)
                    .ok()
                    .and_then(|i| super::member_key(t, i))?;
                Some((k, std::ptr::from_ref(x) as usize))
            })
            .collect();
        self.shapes_map(st, |_, mut g| {
            for (k, at) in &keys {
                let v = g.args.get(at).copied().unwrap_or(Tgt::Unknown);
                g.names.insert(*k, v);
            }
            vec![g]
        });
    }

    /// `TuplePut(t, i, x)`: member `i` of tuple `t` takes the value just evaluated.
    pub(super) fn shapes_tuple_put(&mut self, st: &mut State, t: u16, i: u16) {
        if !st.shapes.active() {
            return;
        }
        let Some(k) = super::member_key(t, i) else {
            return;
        };
        self.shapes_map(st, |_, mut g| {
            let v = g.get(RESULT);
            g.names.insert(k, v);
            vec![g]
        });
    }

    /// Argument `a` of a call was just evaluated: each graph keeps its value for the call.
    pub(super) fn shapes_arg(&mut self, st: &mut State, a: &Value) {
        if !st.shapes.active() {
            return;
        }
        let key = std::ptr::from_ref(a) as usize;
        self.shapes_map(st, |_, mut g| {
            let t = g.get(RESULT);
            g.args.insert(key, t);
            vec![g]
        });
    }

    /// A call is done: its arguments' values go.
    pub(super) fn shapes_args_done(&mut self, st: &mut State, args: &[Value]) {
        let Shapes::Set(gs) = &st.shapes else {
            return;
        };
        if gs.iter().all(|g| g.args.is_empty()) {
            return;
        }
        let keys: Vec<usize> = args
            .iter()
            .map(|a| std::ptr::from_ref(a) as usize)
            .collect();
        self.shapes_map(st, |_, mut g| {
            for k in &keys {
                g.args.remove(k);
            }
            vec![g]
        });
    }

    /// The operands the calls under way at `st` hold.
    pub(super) fn shapes_operands(st: &State) -> BTreeSet<usize> {
        match &st.shapes {
            Shapes::Set(gs) => gs.iter().flat_map(|g| g.args.keys().copied()).collect(),
            _ => BTreeSet::new(),
        }
    }

    /// An exit leaves the calls it stands in: they take no operand any more, so what an operand
    /// held hangs on its own name alone, and is a leak where that name is released on no path
    /// (loft#3324).  `held` are the operands of the calls around the loop it ends in.
    /// `LOFT_RECORDS_NO_OPERANDS_LEFT=1` keeps every operand.
    pub(super) fn shapes_operands_left(&mut self, st: &mut State, held: &BTreeSet<usize>) {
        if Self::shapes_operands(st).is_subset(held)
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_OPERANDS_LEFT").is_some())
        {
            return;
        }
        self.shapes_map(st, |_, mut g| {
            g.args.retain(|k, _| held.contains(k));
            vec![g]
        });
    }

    /// The value of the node just evaluated, per graph: one target, or several alternatives
    /// (a call whose answer is fresh on some paths and an argument's store on others), each a
    /// graph of its own.
    pub(super) fn shapes_value(
        &mut self,
        st: &mut State,
        f: impl Fn(&Self, &mut Graph) -> Vec<Tgt>,
    ) {
        if !st.shapes.active() {
            return;
        }
        // A node `f` minted is the store of the path that answers it: on another alternative's
        // path (a callee that may answer null, or an argument's store) nothing was made, so it
        // ends there instead of standing live with no name on it
        // (`LOFT_RECORDS_SHAPES_NO_ALT_MINT_END=1` keeps it in every alternative).
        let keep_mints =
            crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_ALT_MINT_END").is_some());
        self.shapes_map(st, |run, mut g| {
            let before = g.nodes.len();
            let alts = f(run, &mut g);
            alts.into_iter()
                .map(|t| {
                    let mut h = g.clone();
                    if !keep_mints {
                        for n in before..h.nodes.len() {
                            if u16::try_from(n).map_or(true, |m| t != Tgt::Node(m)) {
                                h.nodes[n].freed = FREED;
                            }
                        }
                    }
                    h.names.insert(RESULT, t);
                    h
                })
                .collect()
        });
    }

    /// A call's answer (`shapes_value`): a slot read, null, an alias, a projection (its root's
    /// store), or a user function's answer read off its summary.  Anything else is unknown.
    pub(super) fn shapes_answer(&mut self, st: &mut State, node: &Value, d: u32, args: &[Value]) {
        if !st.shapes.active() {
            return;
        }
        let name = self.op_name(d).to_string();
        let site = self
            .site_of
            .get(&(std::ptr::from_ref(node) as usize))
            .copied()
            .unwrap_or(u32::MAX);
        let summary = self.call_summary(d);
        // A `-> T?` callee a return of which answers null may do so instead, as the records read
        // it (`Run::call`): a graph of its own, so the arms a null test of the answer opens are
        // followed (`LOFT_RECORDS_SHAPES_NO_NULL_ANSWER=1` mints the record alone).
        let may_null = matches!(self.data.def(d).returned(), crate::data::Type::Optional(_))
            && self.nulls.contains(&d)
            && !crate::env_once!(std::env::var_os("LOFT_RECORDS_SHAPES_NO_NULL_ANSWER").is_some());
        let arg = |run: &Self, g: &Graph, i: u16| {
            args.get(i as usize)
                .map_or(Tgt::Unknown, |a| match run.operand(g, a) {
                    Tgt::Unknown => g
                        .args
                        .get(&(std::ptr::from_ref(a) as usize))
                        .copied()
                        .unwrap_or(Tgt::Unknown),
                    t => t,
                })
        };
        self.shapes_value(st, |run, g| {
            match name.as_str() {
                "OpNullRefSentinel" | "OpRefAlias" | "OpFnRefClosure" | "OpGetDbRef" => {
                    return vec![run.operand(g, node)];
                }
                // A projection names its root's store; its argument may be a projection too.
                n if (crate::use_analysis::is_projection_op(run.data, d)
                    || matches!(n, "OpGetVectorNullable" | "OpVectorRefNullable"))
                    && !n.is_empty() =>
                {
                    return vec![arg(run, g, 0)];
                }
                _ if summary.is_some() => {}
                _ => return vec![Tgt::Unknown],
            }
            // A moved variant is handed the store of each argument its mask names
            // (`Run::own_moved_params`): the callee releases it or answers it as a store of its
            // own, so for this frame it is gone, as the records read it (`call.rs`).
            let moved = run.data.def(d).moved_params();
            for i in 0..args.len().min(64) {
                if moved & (1 << i) != 0
                    && let Tgt::Node(n) = arg(run, g, i as u16)
                    && g.nodes[n as usize].param == u16::MAX
                {
                    let kept = super::Run::answer_keeps(run.data, d, i);
                    g.nodes[n as usize].freed = if kept { KEPT } else { FREED };
                }
            }
            let mut alts = match summary {
                Some(super::Summary::Fresh) => vec![run.mint(g, site)],
                Some(super::Summary::Arg(i)) => vec![arg(run, g, i)],
                Some(super::Summary::Join(i)) => {
                    let a = arg(run, g, i);
                    vec![run.mint(g, site), a]
                }
                Some(super::Summary::Args(mask)) => (0..32u16)
                    .filter(|i| mask & (1 << i) != 0)
                    .map(|i| arg(run, g, i))
                    .collect(),
                Some(super::Summary::Buf(i)) => match arg(run, g, i) {
                    Tgt::Null => vec![run.mint(g, site)],
                    t => vec![t],
                },
                Some(super::Summary::Slot(i, off)) => {
                    let r = arg(run, g, i);
                    vec![g.slot(r, off)]
                }
                Some(super::Summary::JoinSlot(i, off)) => {
                    let r = arg(run, g, i);
                    let s = g.slot(r, off);
                    vec![run.mint(g, site), s]
                }
                Some(super::Summary::BufArg(b, a)) => {
                    let buf = match arg(run, g, b) {
                        Tgt::Null => run.mint(g, site),
                        t => t,
                    };
                    vec![buf, arg(run, g, a)]
                }
                _ => vec![Tgt::Unknown],
            };
            if may_null && !alts.contains(&Tgt::Null) && !alts.contains(&Tgt::Unknown) {
                alts.push(Tgt::Null);
            }
            alts
        });
    }

    /// The witness of a join bind of `x` at `node` (`OpBindOrCopy`): `Some(base)` for a join
    /// arm (`u16::MAX` an opaque fn-ref call, no witness), `None` for any other lowering.
    fn join_witness(&self, node: &Value, x: u16, val: &Value) -> Option<u16> {
        use crate::bind_lowering::{FirstArm, ReArm};
        let at = std::ptr::from_ref(node) as usize;
        if self.first_sets.contains(&at) {
            let function = &self.data.body(self.d_nr).variables;
            match crate::bind_lowering::first_arm(self.data, self.d_nr, function, x, val) {
                FirstArm::CallJoin { base, .. }
                | FirstArm::CallRefJoin { base, .. }
                | FirstArm::NullableCallJoin { base, .. } => Some(base),
                FirstArm::OpaqueCallRef { .. } => Some(u16::MAX),
                _ => None,
            }
        } else {
            match self.rebinds.get(&at).map(|rb| rb.arm) {
                Some(ReArm::Join { base, .. }) => Some(base),
                Some(ReArm::OpaqueCallRef { .. }) => Some(u16::MAX),
                _ => None,
            }
        }
    }

    fn rhs(&self, g: &Graph, v: &Value, is_fn: bool) -> Tgt {
        match v.unspan() {
            Value::Block(b) => b
                .operators
                .last()
                .map_or(Tgt::Unknown, |l| self.rhs(g, l, is_fn)),
            Value::Var(u) => g.get(*u),
            Value::TupleGet(..) => self.operand(g, v),
            Value::FnRef(_, w, _) if *w == u16::MAX => Tgt::Null,
            Value::FnRef(_, w, _) => g.get(*w),
            Value::Null => Tgt::Null,
            Value::Int(_) if is_fn => Tgt::Null,
            Value::Call(d, _)
                if matches!(
                    self.op_name(*d),
                    "OpNullRefSentinel"
                        | "OpRefAlias"
                        | "OpFnRefClosure"
                        | "OpGetDbRef"
                        | "OpRefFromChildRec"
                ) =>
            {
                self.operand(g, v)
            }
            // `OpPlaceRecord(host, tp)` builds the record inside the host's store, so it names
            // that store (`State::placed`); a null host makes a fresh root, which the call's own
            // mint (`bind_target`'s `call_fresh`) answers, and an unknown one stays unknown.
            Value::Call(op, args) if self.op_name(*op) == "OpPlaceRecord" => {
                match args.first().map(|host| self.operand(g, host)) {
                    Some(placed @ Tgt::Node(_)) => placed,
                    _ => Tgt::Unknown,
                }
            }
            _ => Tgt::Unknown,
        }
    }

    /// The two arms of a test: per arm, every graph that may take it, and those of them the
    /// graphs are sure take it (no unknown target and no test the graphs cannot read decided
    /// it).  An arm the records rule out runs only its sure graphs (`shapes_shadow`).
    pub(super) fn shapes_split(&self, cond: &Value, st: &State) -> [(Shapes, Shapes); 2] {
        let sh = &st.shapes;
        let Shapes::Set(gs) = sh else {
            return [(sh.clone(), Shapes::Off), (sh.clone(), Shapes::Off)];
        };
        let (mut t, mut f) = (Vec::new(), Vec::new());
        let (text, main) = if self.shape.explain {
            (self.render(cond), self.source_test(cond))
        } else {
            (String::new(), false)
        };
        for g in gs {
            let (a, b) = self.split_graph(cond, g.clone(), st);
            for (mut g, sure) in a {
                self.note(&mut g, main, |_, _| {
                    format!("`{text}` holds{}", if sure { "" } else { " (not read)" })
                });
                t.push((g, sure));
            }
            for (mut g, sure) in b {
                self.note(&mut g, main, |_, _| {
                    format!("`{text}` fails{}", if sure { "" } else { " (not read)" })
                });
                f.push((g, sure));
            }
        }
        let arm = |v: Vec<(Graph, bool)>| {
            let sure: Vec<Graph> = v
                .iter()
                .filter(|(_, s)| *s)
                .map(|(g, _)| g.clone())
                .collect();
            (
                Shapes::from_graphs(v.into_iter().map(|(g, _)| g)),
                Shapes::from_graphs(sure),
            )
        };
        [arm(t), arm(f)]
    }

    /// The SAME arm of an identity test with one side unknown: that local names the other's
    /// store `t`, unless the records rule the store out for it.  A buffer forgotten past the
    /// cap (`widen`) never names another buffer's store: learned as naming it, one store had
    /// two owners and two frees.  `LOFT_RECORDS_SHAPES_NO_LEARN_ALLOWED=1` learns it either way.
    fn learn(st: &State, g: &Graph, v: &Value, t: Tgt) -> Graph {
        let mut g = g.clone();
        if let Value::Var(x) = v.unspan() {
            let off = crate::env_once!(
                std::env::var_os("LOFT_RECORDS_SHAPES_NO_LEARN_ALLOWED").is_some()
            );
            let t = if off {
                t
            } else {
                Allowed::of(&Self::pts(st, *x)).reduce(&g, t)
            };
            g.names.insert(*x, t);
        }
        g
    }

    #[expect(clippy::many_single_char_names, reason = "the IR's own short names")]
    fn split_graph(
        &self,
        cond: &Value,
        g: Graph,
        st: &State,
    ) -> (Vec<(Graph, bool)>, Vec<(Graph, bool)>) {
        let yes = |g: Graph| (vec![(g, true)], Vec::new());
        let no = |g: Graph| (Vec::new(), vec![(g, true)]);
        let both = |t: Graph, f: Graph| (vec![(t, false)], vec![(f, false)]);
        let set = |mut g: Graph, v: &Value, t: Tgt| {
            if let Value::Var(x) = v.unspan() {
                g.names.insert(*x, t);
            }
            g
        };
        match cond.unspan() {
            Value::Boolean(true) => yes(g),
            Value::Boolean(false) => no(g),
            Value::If(c, then_v, else_v) => {
                let (gt, gf) = self.split_graph(c, g, st);
                let (mut t, mut f) = (Vec::new(), Vec::new());
                for (arm, part) in [(&**then_v, gt), (&**else_v, gf)] {
                    for (x, sx) in part {
                        let (a, b) = self.split_graph(arm, x, st);
                        t.extend(a.into_iter().map(|(y, sy)| (y, sx && sy)));
                        f.extend(b.into_iter().map(|(y, sy)| (y, sx && sy)));
                    }
                }
                (t, f)
            }
            Value::Call(d, a) => {
                let arg = |i: usize| a.get(i).map_or(Tgt::Unknown, |v| self.operand(&g, v));
                match self.op_name(*d) {
                    "OpNot" if a.len() == 1 => {
                        let (t, f) = self.split_graph(&a[0], g, st);
                        (f, t)
                    }
                    "OpRefIsNull" => match arg(0) {
                        Tgt::Null => yes(g),
                        Tgt::Node(n) if g.nodes[n as usize].param != u16::MAX => {
                            both(set(g.clone(), &a[0], Tgt::Null), g)
                        }
                        Tgt::Node(_) => no(g),
                        Tgt::Unknown => both(set(g.clone(), &a[0], Tgt::Null), g),
                    },
                    "OpConvBoolFromRef" => match arg(0) {
                        Tgt::Null => no(g),
                        Tgt::Node(n) if g.nodes[n as usize].param != u16::MAX => {
                            both(g.clone(), set(g, &a[0], Tgt::Null))
                        }
                        Tgt::Node(_) => yes(g),
                        Tgt::Unknown => both(g.clone(), set(g, &a[0], Tgt::Null)),
                    },
                    "OpStoreLive" => match arg(0) {
                        Tgt::Node(n) if g.nodes[n as usize].freed == MAYBE => both(g.clone(), g),
                        Tgt::Node(_) if !g.freed(arg(0)) => yes(g),
                        Tgt::Unknown => both(g.clone(), g),
                        _ => no(g),
                    },
                    // Two closure records in fields, told apart by the record.
                    "OpEqRef" if a.len() == 2 => {
                        let hosted = |t: Tgt| match t {
                            Tgt::Null => true,
                            Tgt::Node(n) => g.nodes[n as usize].hosted != 0,
                            Tgt::Unknown => false,
                        };
                        match (arg(0), arg(1)) {
                            (x, y) if hosted(x) && hosted(y) => {
                                if x == y {
                                    yes(g)
                                } else {
                                    no(g)
                                }
                            }
                            _ => both(g.clone(), g),
                        }
                    }
                    "OpDistinctStore" if a.len() == 2 => {
                        let (x, y) = (arg(0), arg(1));
                        match self.same_ops(&g, &a[0], &a[1]) {
                            Some(true) => no(g),
                            Some(false) => yes(g),
                            // Where one side is unknown, the SAME arm learns it.
                            None => {
                                let sm = match (x, y) {
                                    (Tgt::Unknown, Tgt::Unknown) => g.clone(),
                                    (Tgt::Unknown, t) => Self::learn(st, &g, &a[0], t),
                                    (t, _) => Self::learn(st, &g, &a[1], t),
                                };
                                both(g, sm)
                            }
                        }
                    }
                    _ => both(g.clone(), g),
                }
            }
            _ => both(g.clone(), g),
        }
    }

    /// A free or read of the current subject (`ShapeRun::subject`) in `g`: whether its target
    /// is known there (the veto's evidence).
    fn event(&mut self, g: &Graph, t: Tgt) {
        let Some(name) = self.shape.subject.clone() else {
            return;
        };
        let known = match t {
            Tgt::Null => true,
            Tgt::Node(n) => g.nodes[n as usize].freed != MAYBE,
            Tgt::Unknown => false,
        };
        self.shape
            .events
            .entry((self.line, name))
            .and_modify(|k| *k &= known)
            .or_insert(known);
    }

    /// The stores' facts of a bind of source local `x` to `t` in `g`, away from `old`: `t`'s
    /// store is named by `x`; `old`'s was let go by `x`'s rebind (`Meta::left`).
    fn facts_bind(&mut self, g: &mut Graph, x: u16, t: Tgt, old: Tgt) {
        if !facts_on() || !self.source_local(x) {
            return;
        }
        let xn = self.var_name(x);
        let hold = g.meta.kind.get(&x).copied().unwrap_or(Hold::Owns);
        if let Some(s) = self.story_of(g, t) {
            match hold {
                Hold::Owns => s.owners.insert(xn),
                Hold::Views => s.views.insert(xn),
                Hold::Unknown => s.unsure.insert(xn),
                Hold::Elided => s.elided.insert(xn),
            };
        }
        if let Tgt::Node(n) = old
            && old != t
        {
            g.meta.left.insert(n, (x, true));
        }
    }

    /// What `bind_hold` reads of a bind `x = val`: the own-or-borrow oracle's verdict on the
    /// value (`@FR-O-Oracle`; none for a fn-ref, which holds its record), and whether the rules
    /// make `x` a view where it names its source's store — a struct record (a struct-typed
    /// projection, `@FR-B-View`) or a `&` link (`@FR-B-Ref-Intro`).
    fn bind_inputs(
        &self,
        x: u16,
        val: &Value,
        is_fn: bool,
    ) -> (Option<crate::use_analysis::Own>, bool) {
        // Only the stores' facts read it: the checker's walk does not pay for the oracle.
        let verdict = (!is_fn && facts_on())
            .then(|| crate::use_analysis::ownership_of(self.data, self.d_nr, val));
        // Through a `?`: a discharged element read is a view on the same terms (`@FR-B-View`).
        let view_type = matches!(
            self.data.body(self.d_nr).variables.tp(x).base(),
            crate::data::Type::Reference(..) | crate::data::Type::RefVar(..)
        );
        (verdict, view_type)
    }

    /// How a bind's local `x` holds the store `t` it was bound to in `g`, in the rules' terms
    /// (`Hold`): `verdict` the own-or-borrow oracle's on the value (none for a fn-ref),
    /// `minted_here` the store was made at this bind, `view_type` the local is a struct record
    /// or a `&` link.
    fn bind_hold(
        &self,
        g: &Graph,
        x: u16,
        t: Tgt,
        verdict: Option<crate::use_analysis::Own>,
        minted_here: bool,
        view_type: bool,
    ) -> Hold {
        // Does the lowering bind the local to its source's store?  `base` is the oracle's: a
        // source local or parameter whose store `t` is; or a lowering temp, and then the store
        // is a source's only where another source local names it (a walk's element through its
        // iterator, `@FR-I-Item`), not where only temps hold it (a copy the lowering keeps in
        // `__vdb_N` for the local, `@FR-H-Materialise`, which the local owns).
        let shares = |base: u16| {
            if self.source_local(base) || self.params.contains(&base) {
                same(g, t, g.get(base)) == Some(true)
            } else {
                g.names
                    .iter()
                    .any(|(y, u)| *u == t && *y != RESULT && *y != x && self.source_local(*y))
            }
        };
        match verdict {
            _ if minted_here => Hold::Owns,
            None | Some(crate::use_analysis::Own::Owned) => Hold::Owns,
            Some(crate::use_analysis::Own::Unknown) => Hold::Unknown,
            Some(
                crate::use_analysis::Own::Borrowed { base }
                | crate::use_analysis::Own::Join { base },
            ) => {
                if !shares(base) {
                    Hold::Owns
                } else if view_type {
                    Hold::Views
                } else {
                    Hold::Elided
                }
            }
        }
    }

    /// A walk's hold on its collection bound (`Function::is_walk_hold`): the store each of its
    /// sources names records the walk's line.  The sources are the hold's type deps — the
    /// collection local, or the local whose record holds a field collection.
    fn facts_walk(&mut self, g: &Graph, x: u16) {
        let vars = &self.data.body(self.d_nr).variables;
        if !facts_on() || !vars.is_walk_hold(x) {
            return;
        }
        let line = self.line;
        for y in vars.tp(x).depend() {
            if let Some(s) = self.story_of(g, g.get(y)) {
                s.walks.insert(line);
            }
        }
    }

    /// Free what `t` names in `g`; a second free is a finding.  `cause` is the end as the
    /// store's facts tell it (`Story::ends`).
    fn shape_free(&mut self, g: &mut Graph, t: Tgt, how: &str, cause: &str) {
        self.event(g, t);
        if facts_on() {
            let line = self.line;
            if let Some(s) = self.story_of(g, t) {
                s.ends.insert((line, cause.to_string()));
            }
        }
        if let Tgt::Node(n) = t
            && g.nodes[n as usize].param != u16::MAX
            && !params_off()
        {
            let p = self.var_name(g.nodes[n as usize].param);
            self.shape_find("wrong-end", format!("{how} frees the caller's store `{p}`"));
            self.note(g, true, |_, _| {
                format!("{how} frees the caller's store `{p}`")
            });
            self.witness("wrong-end", g);
            return;
        }
        let Some(n) = g.node(t) else {
            return;
        };
        if n.freed == FREED {
            self.shape_find("double-end", format!("{how} frees a store already freed"));
            self.note(g, true, |run, g| {
                format!("{how} frees {} AGAIN", run.label(g, t))
            });
            self.witness("double-end", g);
        } else {
            let was = self.label(g, t);
            if let Some(n) = g.node(t) {
                n.freed = FREED;
            }
            self.note(g, true, |_, _| format!("{how} frees {was}"));
        }
    }

    /// A record's cascade: each slot its type's drop frees.
    fn shape_cascade(&mut self, g: &mut Graph, t: Tgt, name: &str) {
        let Tgt::Node(n) = t else {
            return;
        };
        let site = g.nodes[n as usize].site;
        let tp = g.nodes[n as usize].hosted;
        let offs = if tp != 0 {
            self.record_type_frees(tp)
        } else if site == u32::MAX {
            return;
        } else if let Some(offs) = self.cascade_frees(SKey { site, older: false }) {
            offs.into_iter().collect()
        } else {
            return;
        };
        let cause = format!("with({})", self.store_name(g, t));
        for off in offs {
            let held = g.slot(t, off);
            // A hidden buffer parameter's store a slot names is the callee's to fill: not
            // judged here.  A parameter the source names, relayed into a capture, is the
            // caller's, and its cascade is a `wrong-end` (as the records judge it).
            if matches!(held, Tgt::Node(h) if g.nodes[h as usize].param != u16::MAX
                && self.data.body(self.d_nr).variables.is_compiler_generated(g.nodes[h as usize].param))
            {
                continue;
            }
            self.shape_free(g, held, &format!("the cascade of `{name}`"), &cause);
        }
    }

    fn shape_use(&mut self, g: &Graph, t: Tgt, what: &str) {
        self.event(g, t);
        if g.freed(t) {
            self.shape_find(
                "use-after-end",
                format!("{what} reads a store after it was freed"),
            );
            let mut g = g.clone();
            self.note(&mut g, true, |run, g| {
                format!("{what} reads {}", run.label(g, t))
            });
            self.witness("use-after-end", &g);
        }
    }

    /// The store `t` a local `v` hands on, to a record's slot or another name: a read of `v`.
    /// A parameter's store is not judged: the caller's records say who else names it.
    fn shape_captured(&mut self, g: &Graph, v: &Value, t: Tgt, how: &str) {
        let foreign = matches!(t, Tgt::Node(n) if g.nodes[n as usize].param != u16::MAX);
        if foreign || !matches!(v.unspan(), Value::Var(_)) {
            return;
        }
        let of = self.render(v);
        let under = self.shape.subject.replace(of.clone());
        self.shape_use(g, t, &format!("{how} `{of}`"));
        self.shape.subject = under;
    }

    /// A call, after the records ran it: its effect on each graph (`shapes_call_effect`), with
    /// the local its first operand names as the subject of the frees and reads it makes.
    pub(super) fn shapes_call(&mut self, st: &mut State, node: &Value, d: u32, args: &[Value]) {
        if !st.shapes.active() {
            return;
        }
        self.shape.subject = args
            .first()
            .filter(|a| matches!(a.unspan(), Value::Var(_) | Value::TupleGet(..)))
            .map(|a| self.render(a));
        self.shapes_walk_reads(st, args);
        self.shapes_write_backs(st, d, args);
        self.shapes_call_effect(st, node, d, args);
        self.shapes_hosted_handed(st, d, args);
        self.shape.subject = None;
    }

    /// `@FR-L-CapOwn` — a struct handed to a call (`set(h, 3)`): the callee may write a fn field
    /// of it, whose old record then releases what it captured.  So each store a record of the
    /// struct holds is freed on some path from here, and a name of it at this line is no
    /// evidence.  Its own cascade (`OpDropAll`) is followed release by release instead.
    fn shapes_hosted_handed(&mut self, st: &mut State, d: u32, args: &[Value]) {
        if !self.summaries.contains_key(&d) || self.op_name(d).ends_with("_OpDropAll") {
            return;
        }
        let handed: Vec<u16> = args
            .iter()
            .filter_map(|a| match a.unspan() {
                Value::Var(x) => Some(*x),
                _ => None,
            })
            .collect();
        self.shapes_map(st, |run, mut g| {
            let records: Vec<Tgt> = handed.iter().flat_map(|h| g.hosted_by(g.get(*h))).collect();
            for rec in records {
                let Tgt::Node(r) = rec else { continue };
                let held: Vec<Tgt> = g.nodes[r as usize].slots.values().copied().collect();
                for t in held {
                    let Some(n) = g.node(t).filter(|n| n.param == u16::MAX) else {
                        continue;
                    };
                    if n.freed == LIVE {
                        n.freed = MAYBE;
                    }
                    for (x, named) in &g.names {
                        if *named == t && *x != RESULT {
                            run.shape.events.insert((run.line, run.var_name(*x)), false);
                        }
                    }
                }
            }
            vec![g]
        });
    }

    /// A call that may write back through a `&` argument (`f(OpCreateStack(w))`, @FR-F-ParamRef)
    /// rebinds `w` in a way the graphs do not follow: the store `w` named is one they cannot
    /// vouch for, so no leak of its site is vetoed (`ShapeRun::lost`), and neither is a records
    /// finding about `w` at this call — the callee's release of `w`'s old store (a `&R?` written
    /// null, @FR-F-ParamRef) happens where the graphs do not look, so their silence at this
    /// line is no evidence (`LOFT_RECORDS_NO_WRITE_BACK_EVENT=1` vetoes it, as before).
    /// That store is maybe freed from here on, so a later free of it, by `w` or by the backing
    /// that made it, is no evidence either (`LOFT_RECORDS_NO_WRITE_BACK_MAYBE=1` keeps it live).
    fn shapes_write_backs(&mut self, st: &mut State, d: u32, args: &[Value]) {
        let callee = self.data.def(d).name();
        let callee = callee.strip_prefix("n_").unwrap_or(callee).to_string();
        for (i, a) in args.iter().enumerate() {
            let Value::Call(op, cargs) = a.unspan() else {
                continue;
            };
            let replaces = u16::try_from(i).is_ok_and(|p| {
                self.data
                    .walk_replaced
                    .get(&d)
                    .is_some_and(|ps| ps.contains(&p))
            });
            if self.op_name(*op) != "OpCreateStack"
                || !(replaces || super::call::may_write_back(self.data, d, i))
            {
                continue;
            }
            let Some(Value::Var(w)) = cargs.first().map(Value::unspan) else {
                continue;
            };
            let w = *w;
            if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_WRITE_BACK_EVENT").is_some()) {
                self.shape
                    .events
                    .insert((self.line, self.var_name(w)), false);
            }
            let cause = format!("`{callee}` replaced `{}`", self.var_name(w));
            let releases = super::call::may_write_back(self.data, d, i)
                && !crate::env_once!(
                    std::env::var_os("LOFT_RECORDS_NO_WRITE_BACK_MAYBE").is_some()
                );
            let entry_only = self.writes_an_entry(d, i, w);
            self.shapes_map(st, |run, mut g| {
                let own = g.get(w);
                if let Tgt::Node(n) = own {
                    run.shape.lost.insert(g.nodes[n as usize].site);
                }
                let t = run.walk_node(&g, w);
                if releases && let Tgt::Node(n) = t {
                    let node = &mut g.nodes[n as usize];
                    if node.freed == LIVE {
                        node.freed = MAYBE;
                    }
                    run.shape.lost.insert(node.site);
                }
                if !entry_only && !run.below_walked(&g, w, t) {
                    run.replace_walked(&mut g, t, &cause);
                }
                vec![g]
            });
        }
    }

    /// Does the call `d` write entries of the keyed collection `w` it takes as its `&` argument
    /// `i` (`s[k] = null`) and never the collection itself?  A walk over `w` goes on over the
    /// collection it started with.
    fn writes_an_entry(&self, d: u32, i: usize, w: u16) -> bool {
        crate::data::is_keyed(self.data.body(self.d_nr).variables.tp(w).base())
            && !super::call::may_write_back(self.data, d, i)
            && !super::call::replaces_keyed_in_place(self.data, d, i, 0)
    }

    /// The node the collection local `c` is kept in: its own, or — for a collection the graphs
    /// do not follow, a vector field read out of its record (`v = OpGetField(__vdb_1, …)`) —
    /// the node of a local its type depends on (@PLN237 H4).
    fn walk_node(&self, g: &Graph, c: u16) -> Tgt {
        let vars = &self.data.body(self.d_nr).variables;
        let mut todo = vec![(c, 0u8)];
        while let Some((v, depth)) = todo.pop() {
            if let t @ Tgt::Node(_) = g.get(v) {
                return t;
            }
            if depth < 3 && v < vars.count() {
                todo.extend(vars.tp(v).depend().into_iter().map(|d| (d, depth + 1)));
            }
        }
        Tgt::Unknown
    }

    /// `@FR-I-Replace` — is `w` a part BELOW a collection a walk keeps in node `t`: a place
    /// other than that collection's local whose type views it (an element `v[i]`, a field of
    /// one, a link to either)?  Replacing such a part writes it in place, and the walk goes on
    /// over the collection it started with — the parser reads a longer place the same way
    /// (`ReplacePlace::replaces`).  The collection itself, a link to it and a record holding
    /// it name no walked local in their deps, so their replacement stays a replacement.
    fn below_walked(&self, g: &Graph, w: u16, t: Tgt) -> bool {
        let vars = &self.data.body(self.d_nr).variables;
        g.holds.values().any(|&(c, n, _)| {
            if n != t || c == w {
                return false;
            }
            let mut todo = vec![(w, 0u8)];
            while let Some((v, depth)) = todo.pop() {
                if v != w && v == c {
                    return true;
                }
                if depth < 3 && v < vars.count() {
                    todo.extend(vars.tp(v).depend().into_iter().map(|d| (d, depth + 1)));
                }
            }
            false
        })
    }

    /// The collection in node `t` is replaced in place: every walk over it reads what replaced
    /// it from here (`Graph::holds`), so its next read is a use after end.
    fn replace_walked(&self, g: &mut Graph, t: Tgt, cause: &str) {
        if !matches!(t, Tgt::Node(_)) {
            return;
        }
        let keys: Vec<u16> = g
            .holds
            .iter()
            .filter(|(_, (_, n, _))| *n == t)
            .map(|(k, _)| *k)
            .collect();
        for k in keys {
            if let Some(h) = g.holds.get_mut(&k) {
                h.2 = true;
            }
            g.meta
                .replaced
                .entry(k)
                .or_insert_with(|| (self.line, cause.to_string()));
        }
    }

    /// `x = val` (after `shapes_bind`): a walk begins where `x` is a walk's hold
    /// (`Function::is_walk_hold`) or its iteration state (`OpIterate(src, …)`); its collection
    /// is the local `src` (or the hold's value) is rooted at, or the one the hold's type
    /// depends on (a keyed snapshot, `n_hash_sorted(h, …)`).  Any other bind of `x` ends the
    /// walk it kept (`Graph::holds`, @PLN237 H4).
    pub(super) fn shapes_walk_bind(&mut self, st: &mut State, x: u16, val: &Value) {
        if !st.shapes.active() {
            return;
        }
        let vars = &self.data.body(self.d_nr).variables;
        let hold = x < vars.count() && vars.is_walk_hold(x);
        let src = match val.unspan() {
            Value::Call(d, a) if self.op_name(*d) == "OpIterate" => a.first(),
            // A hold bound to null (its declaration, or its reset past the walk) walks nothing.
            Value::Null => None,
            Value::Call(d, _) if self.op_name(*d) == "OpNullRefSentinel" => None,
            _ if hold => Some(val),
            _ => None,
        };
        // `x` keeps a walk, or is the collection a walk steps by name (its iteration state,
        // `OpStepKey(state, x, …)`, not a hold, which keeps the store it was bound to).
        let (kept, stepped) = match &st.shapes {
            Shapes::Set(gs) => (
                gs.iter().any(|g| g.holds.contains_key(&x)),
                gs.iter().any(|g| {
                    g.holds
                        .iter()
                        .any(|(k, (c, _, _))| *c == x && !vars.is_walk_hold(*k))
                }),
            ),
            _ => (false, false),
        };
        if src.is_none() && !kept && !stepped {
            return;
        }
        let cause = format!("`{}` was rebound", self.var_name(x));
        let root = src.and_then(|v| Self::root_var(Some(v), self.ops.get_field));
        let deps: Vec<u16> = if hold {
            vars.tp(x).depend()
        } else {
            Vec::new()
        };
        self.shapes_map(st, |run, mut g| {
            if stepped {
                // The walks stepping `x` by name read the store it names now.
                let now = run.walk_node(&g, x);
                let vars = &run.data.body(run.d_nr).variables;
                let keys: Vec<u16> = g
                    .holds
                    .iter()
                    .filter(|(k, (c, t, _))| *c == x && !vars.is_walk_hold(**k) && *t != now)
                    .map(|(k, _)| *k)
                    .collect();
                for k in keys {
                    if let Some(h) = g.holds.get_mut(&k) {
                        h.2 = true;
                    }
                    g.meta
                        .replaced
                        .entry(k)
                        .or_insert_with(|| (run.line, cause.clone()));
                }
            }
            g.holds.remove(&x);
            g.meta.replaced.remove(&x);
            if src.is_some() {
                let walk = root
                    .and_then(|r| {
                        g.holds.get(&r).copied().or_else(|| {
                            let t = run.walk_node(&g, r);
                            matches!(t, Tgt::Node(_)).then_some((r, t, false))
                        })
                    })
                    .or_else(|| {
                        deps.iter().find_map(|d| {
                            let t = run.walk_node(&g, *d);
                            matches!(t, Tgt::Node(_)).then_some((*d, t, false))
                        })
                    });
                if let Some(w) = walk {
                    g.holds.insert(x, w);
                }
            }
            vec![g]
        });
    }

    /// `@FR-I-Replace` — a keyed walk switched onto its copy (`walk switch`,
    /// `OpReplaceKeyed(src, copy)`): each step reads `copy` from here, so a walk stepping `src`
    /// by name now steps `copy`, and a later replace of `src` is not its collection's.
    pub(super) fn shapes_walk_onto(&mut self, st: &mut State, src: u16, copy: u16) {
        if !st.shapes.active() {
            return;
        }
        self.shapes_map(st, |run, mut g| {
            let now = run.walk_node(&g, copy);
            let vars = &run.data.body(run.d_nr).variables;
            for (k, h) in &mut g.holds {
                if h.0 == src && !vars.is_walk_hold(*k) {
                    *h = (copy, now, false);
                }
            }
            vec![g]
        });
    }

    /// A read through a walk's hold or iteration state (an argument `k` of the call being
    /// evaluated): where the collection was replaced since the walk began, or freed, the walk
    /// reads what it did not start with — a use after end (`@FR-I-Replace`, @PLN237 H4).
    fn shapes_walk_reads(&mut self, st: &State, args: &[Value]) {
        let Shapes::Set(gs) = &st.shapes else {
            return;
        };
        for a in args {
            let Value::Var(k) = a.unspan() else {
                continue;
            };
            for g in gs {
                let Some(&(c, t, replaced)) = g.holds.get(k) else {
                    continue;
                };
                let freed = !g.names.contains_key(k) && g.freed(t);
                if !replaced && !freed {
                    continue;
                }
                let cn = self.var_name(c);
                let why = g.meta.replaced.get(k).map_or_else(
                    || "its store was freed".to_string(),
                    |(l, cause)| format!("{cause} at line {l}"),
                );
                self.shape_find(
                    "use-after-end",
                    format!(
                        "the walk over `{cn}` reads it after {why}: a walk keeps the collection \
                         it started with"
                    ),
                );
                self.witness("use-after-end", g);
            }
        }
    }

    /// A capture of the closure a struct's fn field holds, read through the struct
    /// (`Run::free_field_capture`): freed where the witness `w` names another store.
    fn free_captured_place(&mut self, st: &mut State, a: &Value, w: &Value) {
        let what = format!("the guarded free of `{}`", self.render(a));
        self.shapes_map(st, |run, g| {
            let t = run.operand(&g, a);
            if !matches!(t, Tgt::Node(h) if g.nodes[h as usize].param == u16::MAX) {
                return vec![g];
            }
            let free = |run: &mut Self, mut g: Graph| {
                let cause = format!("end({})", run.render(a));
                run.shape_free(&mut g, t, &what, &cause);
                g
            };
            match run.same_ops(&g, a, w) {
                Some(true) => vec![g],
                Some(false) => vec![free(run, g)],
                None => vec![g.clone(), free(run, g)],
            }
        });
    }

    /// A call's effect on each graph, one arm per op.
    #[expect(
        clippy::too_many_lines,
        reason = "one arm per op a closure's life runs"
    )]
    #[expect(clippy::many_single_char_names, reason = "the IR's own short names")]
    fn shapes_call_effect(&mut self, st: &mut State, node: &Value, d: u32, args: &[Value]) {
        if !st.shapes.active() {
            return;
        }
        let name = self.op_name(d).to_string();
        let var0 = Self::first_var(args, 0);
        let at = std::ptr::from_ref(node) as usize;
        let reset = self.resets.contains(&at);
        let cond_reset = self.cond_resets.contains(&at);
        match name.as_str() {
            // A keyed walk over a collection a local names holds no temp: `OpIterate` takes the
            // collection itself at the walk's start (`Function::is_walk_hold`'s other case).
            "OpIterate" if facts_on() => {
                let Some(y) = var0 else { return };
                if self.data.body(self.d_nr).variables.is_walk_hold(y) || !self.source_local(y) {
                    return;
                }
                let line = self.line;
                self.shapes_map(st, |run, g| {
                    if let Some(s) = run.story_of(&g, g.get(y)) {
                        s.walks.insert(line);
                    }
                    vec![g]
                });
            }
            "OpDatabase" | "OpDatabaseNP" => {
                let Some(r) = var0 else { return };
                let named = Self::stores_of(&Self::pts(st, r));
                let site = named.iter().find(|k| !k.older).map_or(u32::MAX, |k| k.site);
                // Null on some paths and a store on others, `r` names two stores now: the one made
                // again in place, and the one this op makes where it was null.
                let made = (self.site_of.get(&at).copied())
                    .filter(|s| named.iter().any(|k| !k.older && k.site == *s))
                    .unwrap_or(site);
                let rn = self.var_name(r);
                // A keyed re-mint clears the whole store its name holds
                // (`Run::keyed_remint_container`): the record holding the field it views ends.
                // Which record that is, the records say (`Run::keyed_ended`, filled by their
                // twin `Run::remint_ends_placed`) — the graphs may not follow the view: a `&`
                // parameter's field has no node.
                let caller = Self::pts(st, r).iter().find_map(|p| match *p {
                    super::Pt::Param(q) if self.keyed_remint_container(r, q) => Some(q),
                    _ => None,
                });
                let containers = std::mem::take(&mut self.keyed_ended);
                self.shapes_map(st, |run, mut g| {
                    let how = format!("the re-mint OpDatabase({rn})");
                    if let Some(q) = caller {
                        let p = run.var_name(q);
                        run.shape_find(
                            "wrong-end",
                            format!("{how} clears the caller's store `{p}`"),
                        );
                        run.note(&mut g, true, |_, _| {
                            format!("{how} clears the caller's store `{p}`")
                        });
                        run.witness("wrong-end", &g);
                    }
                    let mut ended = Vec::new();
                    for &y in &containers {
                        if let Tgt::Node(n) = g.get(y)
                            && g.nodes[n as usize].param == u16::MAX
                            && !ended.contains(&n)
                        {
                            run.shape_free(&mut g, Tgt::Node(n), &how, &how);
                            ended.push(n);
                        }
                    }
                    if matches!(g.get(r), Tgt::Node(n) if ended.contains(&n)) {
                        let old = g.get(r);
                        let t = run.mint(&mut g, made);
                        g.names.insert(r, t);
                        g.meta.kind.insert(r, Hold::Owns);
                        run.facts_bind(&mut g, r, t, old);
                        return vec![g];
                    }
                    // A store the local still names is re-initialised in place.
                    if let Tgt::Node(n) = g.get(r) {
                        run.replace_walked(&mut g, Tgt::Node(n), &format!("`{rn}` was made again"));
                        let node = &mut g.nodes[n as usize];
                        node.freed = LIVE;
                        node.slots.clear();
                        node.site = site;
                        run.note(&mut g, true, |run, g| {
                            format!(
                                "`{rn}` re-initialised in place: {}",
                                run.label(g, Tgt::Node(n))
                            )
                        });
                    } else {
                        let t = run.mint(&mut g, made);
                        g.names.insert(r, t);
                        g.meta.kind.insert(r, Hold::Owns);
                        run.facts_bind(&mut g, r, t, Tgt::Null);
                        run.note(&mut g, true, |run, g| {
                            format!("`{rn}` = a new {}", run.label(g, t))
                        });
                    }
                    vec![g]
                });
            }
            // A keyed collection's contents replaced in place (`c = [...]`): a walk over it
            // reads what replaced it (@PLN237 H4).
            "OpReplaceKeyed" if self.in_walk_switch == 0 => {
                let Some(c) = Self::root_var(args.get(1), self.ops.get_field) else {
                    return;
                };
                let cause = format!("`{}` was replaced", self.var_name(c));
                // The type's `0x8000` bit frees the source collection after the replace, as a
                // record copy's does: without that end the graphs saw one free of a store the
                // records had freed twice, and vetoed the finding (loft#3252).
                // An argument after the type names a store the replace leaves alone (`f() ?? d`:
                // the source may be `d` itself), so only a source told apart from each is freed.
                let source = var0.filter(|_| {
                    matches!(args.get(2).map(Value::unspan),
                        Some(Value::Int(t)) if t & 0x8000 != 0)
                });
                self.shapes_map(st, |run, mut g| {
                    let t = run.walk_node(&g, c);
                    run.replace_walked(&mut g, t, &cause);
                    if let Some(src) = source
                        && let from @ Tgt::Node(a) = g.get(src)
                        && g.nodes[a as usize].param == u16::MAX
                        && args.iter().skip(3).all(|held| match held.unspan() {
                            Value::Var(h) => same(&g, from, g.get(*h)) == Some(false),
                            _ => false,
                        })
                    {
                        let what =
                            format!("the replace's free of its source `{}`", run.var_name(src));
                        let ended = run.end_cause(&g, src);
                        run.shape_free(&mut g, from, &what, &ended);
                    }
                    vec![g]
                });
            }
            // `OpEvacuate(h, off, home, tp)` (`@FR-H-RefHome`): the record `h@off` names is
            // copied into `h`'s store and the slot re-pointed at the copy, which lives as long
            // as `h`'s store.  An evacuated record holds no stored reference, so the copy is
            // named as `h`'s own node.
            "OpEvacuate" => {
                let (Some(r), Some(off)) = (var0, Self::const_offset(args.get(1))) else {
                    return;
                };
                self.shapes_map(st, |_, mut g| {
                    let rec = g.get(r);
                    if matches!(rec, Tgt::Node(_))
                        && let Some(n) = g.node(rec)
                    {
                        n.slots.insert(off, rec);
                    }
                    vec![g]
                });
            }
            // A capture written into the record of a struct's field, read in place: the frame's
            // hand-over at an exit.  A field whose build is not known gets a record of its own.
            "OpSetDbRef"
                if args
                    .first()
                    .is_some_and(|p| self.hosted_place(p, "OpRefFromChildRec").is_some()) =>
            {
                let (Some((h, slot, tp)), Some(off), Some(v)) = (
                    self.hosted_place(&args[0], "OpRefFromChildRec"),
                    Self::const_offset(args.get(1)),
                    args.get(2),
                ) else {
                    return;
                };
                self.shapes_map(st, |run, mut g| {
                    let t = run.operand(&g, v);
                    let host = g.get(h);
                    if g.written_slot(host, slot).is_none() && matches!(host, Tgt::Node(_)) {
                        g.host(host, slot, tp);
                    }
                    run.shape_captured(&g, v, t, "the capture of");
                    let rec = g.written_slot(host, slot).unwrap_or(Tgt::Unknown);
                    if let Some(n) = g.node(rec) {
                        n.slots.insert(off, t);
                    }
                    vec![g]
                });
            }
            "OpSetDbRef" => {
                let (Some(r), Some(off), Some(v)) =
                    (var0, Self::const_offset(args.get(1)), args.get(2))
                else {
                    return;
                };
                let rn = self.var_name(r);
                self.shapes_map(st, |run, mut g| {
                    let t = run.operand(&g, v);
                    let rec = g.get(r);
                    run.shape_use(&g, rec, &format!("a write into `{rn}`"));
                    run.shape_captured(&g, v, t, "the capture of");
                    if facts_on() && matches!(rec, Tgt::Node(_)) && matches!(t, Tgt::Node(_)) {
                        // By the store's name: the source locals that name it are its own facts.
                        let (holder, held) = (run.store_name(&g, rec), run.store_name(&g, t));
                        if let Some(s) = run.story_of(&g, t) {
                            s.held_in.insert(holder);
                        }
                        if let Some(s) = run.story_of(&g, rec) {
                            s.holds.insert(held);
                        }
                    }
                    if let Some(n) = g.node(rec) {
                        n.slots.insert(off, t);
                        if run.shape.explain
                            && let (Tgt::Node(ri), Some(Value::Var(u))) = (rec, v.unspan().into())
                        {
                            g.meta.from.insert((ri, off), run.var_name(*u));
                        }
                        let main = matches!(t, Tgt::Node(_));
                        run.note(&mut g, main, |run, g| {
                            format!("`{rn}`@{off} = {}", run.label(g, t))
                        });
                    }
                    vec![g]
                });
            }
            // A fn field emptied (`h.f = <a closure that captures nothing>`): the struct holds no
            // closure record there from here on.
            "OpClearKeyed" => {
                let Some((h, slot, _)) = self.hosted_place(node, "OpClearKeyed") else {
                    return;
                };
                self.shapes_map(st, |_, mut g| {
                    let host = g.get(h);
                    if g.written_slot(host, slot).is_some()
                        && let Some(n) = g.node(host)
                    {
                        n.slots.insert(slot, Tgt::Null);
                    }
                    vec![g]
                });
            }
            // A copy of a record's fields; the type's `0x8000` bit frees the source store after
            // it (a move of a fresh value, `state::io::replace_keyed`), bare: its fields go on
            // in the copy.
            "OpCopyRecord" => {
                let (Some(src), Some(dst)) = (var0, Self::first_var(args, 1)) else {
                    return;
                };
                let moves = matches!(args.get(2).map(Value::unspan),
                    Some(Value::Int(t)) if t & 0x8000 != 0);
                let what = format!("the copy's free of its source `{}`", self.var_name(src));
                self.shapes_map(st, |run, mut g| {
                    let from = g.get(src);
                    if let (Tgt::Node(a), Tgt::Node(b)) = (from, g.get(dst)) {
                        let slots = g.nodes[a as usize].slots.clone();
                        g.nodes[b as usize].slots = slots;
                    }
                    if moves
                        && matches!(from, Tgt::Node(a) if g.nodes[a as usize].param == u16::MAX)
                    {
                        let cause = run.end_cause(&g, src);
                        run.shape_free(&mut g, from, &what, &cause);
                    }
                    vec![g]
                });
            }
            // A tuple member freed (`OpFreeRef(c.0)`), or a record's slot
            // (`OpFreeRef(OpGetDbRef(___clos_1, 0))`, a rebuild's free of the old capture): its
            // store, no local to reset.
            "OpFreeRef"
                if matches!(
                    args.first().map(Value::unspan),
                    Some(Value::TupleGet(..) | Value::Call(..))
                ) =>
            {
                let a = &args[0];
                let what = format!("`OpFreeRef({})`", self.render(a));
                self.shapes_map(st, |run, mut g| {
                    let t = run.operand(&g, a);
                    if matches!(t, Tgt::Node(h) if g.nodes[h as usize].param == u16::MAX) {
                        let cause = format!("end({})", run.render(a));
                        run.shape_free(&mut g, t, &what, &cause);
                    }
                    vec![g]
                });
            }
            "OpFreeRef" => {
                let Some(x) = var0 else { return };
                let xn = self.var_name(x);
                // The parameters the records say `x` may name before the free: a parameter's
                // store is freed (a `wrong-end`) only where they agree.
                let agreed = std::mem::take(&mut self.shape.free_params);
                self.shapes_map(st, |run, mut g| {
                    let t = g.get(x);
                    if matches!(t, Tgt::Node(n) if g.nodes[n as usize].param != u16::MAX
                        && !agreed.contains(&g.nodes[n as usize].param))
                    {
                        if reset {
                            g.names.insert(x, Tgt::Null);
                        }
                        return vec![g];
                    }
                    let cause = run.end_cause(&g, x);
                    run.shape_free(&mut g, t, &format!("`OpFreeRef({xn})`"), &cause);
                    if reset {
                        g.names.insert(x, Tgt::Null);
                    }
                    vec![g]
                });
            }
            "OpFreeRefIfDistinct" => {
                if super::field_capture_free()
                    && let (Some(a), Some(w)) = (args.first(), args.get(1))
                    && matches!(a.unspan(), Value::Call(..))
                {
                    self.free_captured_place(st, a, w);
                    return;
                }
                let (Some(x), Some(w)) = (var0, args.get(1)) else {
                    return;
                };
                let xn = self.var_name(x);
                self.shapes_map(st, |run, g| {
                    let t = g.get(x);
                    // A parameter's store is not judged at a guarded free: the guard asked
                    // its witness (as the records do, `Run::end_only`) — unless the witness is
                    // certainly another store, when the guard is distinct and the free runs
                    // on the caller's store (`@FR-O-Buffer`).
                    // A record a parameter's slot names is not judged away: the guard asks the
                    // parameter's store, which is not that record's (`Graph::param_slot`).
                    if matches!(t, Tgt::Node(n) if g.nodes[n as usize].param != u16::MAX
                        && !g.nodes[n as usize].slot_of)
                        && !(guarded_rest_reports() && run.same_ops(&g, &args[0], w) == Some(false))
                    {
                        return vec![g];
                    }
                    let free = |run: &mut Self, mut g: Graph| {
                        let cause = run.end_cause(&g, x);
                        run.shape_free(&mut g, t, &format!("the guarded free of `{xn}`"), &cause);
                        if cond_reset {
                            g.names.insert(x, Tgt::Null);
                        }
                        g
                    };
                    let out = match run.same_ops(&g, &args[0], w) {
                        Some(true) => vec![g],
                        Some(false) => vec![free(run, g)],
                        None => vec![g.clone(), free(run, g)],
                    };
                    // A lift temp or a reassigned owner is reset after the guarded free
                    // whether or not it ran (`Run::resets`, as for `OpFreeRef`).
                    out.into_iter()
                        .map(|mut g| {
                            if reset {
                                g.names.insert(x, Tgt::Null);
                            }
                            g
                        })
                        .collect()
                });
            }
            // An assignment written as a call: the local `x` takes the value's target (an
            // owner witness `__own_x = x`).
            "OpPutRef" => {
                let (Some(x), Some(v)) = (var0, args.get(1)) else {
                    return;
                };
                self.shapes_map(st, |run, mut g| {
                    let t = run.operand(&g, v);
                    g.names.insert(x, t);
                    vec![g]
                });
            }
            // A local set to null in place (a lift let go once its store went on).
            "OpInitRefSentinel" => {
                let Some(x) = var0 else { return };
                self.shapes_map(st, |_, mut g| {
                    g.names.insert(x, Tgt::Null);
                    vec![g]
                });
            }
            "OpDropFnRef" => {
                let Some(f) = var0 else { return };
                let fname = self.var_name(f);
                self.shapes_map(st, |run, mut g| {
                    let t = g.get(f);
                    run.shape_cascade(&mut g, t, &fname);
                    vec![g]
                });
            }
            "OpFnRefDetachShared" => {
                let (Some(old), Some(new)) = (var0, Self::first_var(args, 1)) else {
                    return;
                };
                self.shapes_map(st, |_, g| {
                    let (o, n) = (g.get(old), g.get(new));
                    let mut nulled = g.clone();
                    nulled.names.insert(old, Tgt::Null);
                    match (o, same(&g, o, n)) {
                        (Tgt::Null, _) | (_, Some(true)) => vec![nulled],
                        (_, Some(false)) => vec![g],
                        (_, None) => vec![g, nulled],
                    }
                });
            }
            "OpRefAlias" => {
                let Some(a) = args.first() else { return };
                self.shapes_map(st, |run, g| {
                    let t = run.operand(&g, a);
                    run.shape_captured(&g, a, t, "a second name of");
                    vec![g]
                });
            }
            n if n.ends_with("_OpDropAll") => {
                let Some(r) = var0 else { return };
                let of_record = n.contains("__closure_");
                let rn = self.var_name(r);
                self.shapes_map(st, |run, mut g| {
                    let t = g.get(r);
                    if of_record {
                        run.shape_cascade(&mut g, t, &rn);
                        return vec![g];
                    }
                    // A struct's cascade runs that of the closure record in each fn field.
                    for held in g.hosted_by(t) {
                        run.shape_cascade(&mut g, held, &rn);
                    }
                    vec![g]
                });
            }
            n if n.starts_with("OpGet")
                || n.starts_with("OpSet")
                || self.summaries.contains_key(&d) =>
            {
                // The operands read: a local, a tuple member (`c.0`), or a reference a local's
                // record holds (`OpGetDbRef(h, 0)`: `h.r.n` reads the record `h.r` names).
                let named = |a: &&Value| {
                    matches!(a.unspan(), Value::Var(_) | Value::TupleGet(..))
                        || matches!(a.unspan(), Value::Call(g, ga)
                            if self.op_name(*g) == "OpGetDbRef"
                                && matches!(ga.first().map(Value::unspan), Some(Value::Var(_)))
                                && Self::const_offset(ga.get(1)).is_some())
                };
                let read: Vec<&Value> = if self.summaries.contains_key(&d) {
                    args.iter().filter(named).collect()
                } else {
                    args.first().into_iter().filter(named).collect()
                };
                for a in read {
                    self.shape.subject = Some(self.render(a));
                    let what = format!("`{n}` on `{}`", self.render(a));
                    self.shapes_map(st, |run, g| {
                        let t = run.operand(&g, a);
                        run.shape_use(&g, t, &what);
                        vec![g]
                    });
                }
            }
            _ => {}
        }
    }

    /// An arm the records rule out where some graph runs: the graphs go through it on a copy of
    /// this walk, whose records' state and findings are thrown away, so the records' own
    /// reading is unchanged.  A `break` or `return` inside it loses those graphs.
    pub(super) fn shapes_shadow(&mut self, body: &Value, st: State) -> Shapes {
        self.shape.shadowed += 1;
        let mut run = self.clone();
        run.loops = Vec::new();
        run.traced = false;
        run.shape.in_shadow = true;
        let out = run.eval(body, st);
        // The sites the copy made: adopted (their origin only), so a node's site means the same
        // site out here — the walk itself finds them under the same IR node later.
        for (at, site) in &run.site_of {
            if !self.site_of.contains_key(at) && (*site as usize) >= self.sites.len() {
                while self.sites.len() < *site as usize {
                    self.sites.push(super::SiteRec::default());
                }
                self.sites.push(super::SiteRec {
                    origin: run.sites[*site as usize].origin.clone(),
                    ..Default::default()
                });
                self.site_of.insert(*at, *site);
            }
        }
        for (k, d) in run.shape.findings {
            self.shape.findings.entry(k).or_insert(d);
        }
        self.shape.top |= run.shape.top;
        if self.shape.top_at.is_none() {
            self.shape.top_at = run.shape.top_at;
        }
        self.shape.max = self.shape.max.max(run.shape.max);
        self.shape.shadowed = run.shape.shadowed;
        // The copy started from this walk's facts: what it adds is a path the graphs run.
        self.shape.story = std::mem::take(&mut run.shape.story);
        // The copy started from this walk's evidence: what it adds is a path the graphs run.
        self.shape.events = std::mem::take(&mut run.shape.events);
        self.shape.lost = std::mem::take(&mut run.shape.lost);
        self.shape.exit_live = std::mem::take(&mut run.shape.exit_live);
        self.shape.exit_unsure = std::mem::take(&mut run.shape.exit_unsure);
        self.shape.seen = std::mem::take(&mut run.shape.seen);
        self.shape.minted = std::mem::take(&mut run.shape.minted);
        out.map_or(Shapes::Off, |(s, _)| s.shapes)
    }

    /// A return: it hands out the value it returns, which must not be freed (the value
    /// register holds it, whatever the expression).  `named`: the local it is, where the return is
    /// of a plain one, whose store at the return is then known too (`Shapes::vetoes`).
    pub(super) fn shapes_return(&mut self, st: &mut State, named: Option<u16>) {
        if !st.shapes.active() {
            return;
        }
        // What the answer reaches is judged here, target by target: evidence under no name, for the
        // records' finding about a capture that leaves (`Run::leaving_captures`).
        let subject = self.shape.subject.replace(String::new());
        self.shapes_map(st, |run, g| {
            let t = g.get(RESULT);
            run.event(&g, t);
            if let Some(x) = named {
                let under = run.shape.subject.replace(run.var_name(x));
                run.event(&g, t);
                run.shape.subject = under;
            }
            run.shape_use(&g, t, "the return");
            run.shape_buffer_left(&g, t);
            if facts_on()
                && let Some(s) = run.story_of(&g, t)
            {
                s.returned = true;
            }
            // What the value reaches goes with it: a capture the frame freed is read by the
            // caller through the record it hands out.
            let mut seen = BTreeSet::new();
            let mut todo = vec![t];
            while let Some(next) = todo.pop() {
                // A null or unknown slot ends nothing: the walk goes on with the rest.
                let Tgt::Node(n) = next else {
                    continue;
                };
                // A closure record's captures only: a stored reference in a field owns nothing.
                let site = g.nodes[n as usize].site;
                if !seen.insert(n) {
                    continue;
                }
                // The record a struct's fn field holds leaves with the struct, and what its cascade
                // frees with it (`hosted.rs`).
                let tp = g.nodes[n as usize].hosted;
                if tp != 0 {
                    for off in run.record_type_frees(tp) {
                        let held = g.slot(next, off);
                        if g.freed(held) {
                            let what = "the return hands out a struct whose closure's capture";
                            run.shape_use(&g, held, what);
                        } else {
                            todo.push(held);
                        }
                    }
                    continue;
                }
                if hosted_answer_followed() {
                    todo.extend(g.hosted_by(next));
                }
                if site == u32::MAX || run.cascade_frees(SKey { site, older: false }).is_none() {
                    // Not looked into: an answer that hosts a record, or a capture that holds
                    // more, is no evidence about what it reaches.
                    if next == t || !g.nodes[n as usize].slots.is_empty() {
                        run.event(&g, Tgt::Unknown);
                    }
                    continue;
                }
                for s in g.nodes[n as usize].slots.values() {
                    run.event(&g, *s);
                    if g.freed(*s) {
                        run.shape_use(&g, *s, "the return hands out a record whose capture");
                    } else {
                        todo.push(*s);
                    }
                }
            }
            vec![g]
        });
        self.shape.subject = subject;
    }

    /// An exit (a return, the function's end): every store of this frame still live that the
    /// answer and the parameters do not reach is a leak there (`ShapeRun::exit_live`), unless
    /// an unknown target among them could be it (`exit_unsure`).  The parameters' own names
    /// count: a store bound to a buffer parameter goes back to the caller.
    ///
    /// `@FR-B-Ref-Write` — and a `&` parameter's name is its CALLER's binding, so the store it
    /// names at an exit is read by the caller after it: freed here, that is a use after the
    /// end, as the records judge every parameter at an exit (`Run::exit`'s holders).  A
    /// plain bind re-pointing the parameter at a local of this frame (`u = w`, lowered as a
    /// `Set` and not as the copy into the caller's record) hands the caller a store the
    /// frame then frees; without this the graphs followed that free with nothing to say, and
    /// vetoed the records' finding.  `LOFT_RECORDS_NO_REF_PARAM_EXIT=1` judges no parameter.
    pub(super) fn shapes_exit(&mut self, st: &mut State) {
        if !st.shapes.active() {
            return;
        }
        self.shapes_operands_left(st, &BTreeSet::new());
        let params: Vec<u16> = self.params.clone();
        if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_REF_PARAM_EXIT").is_some()) {
            let attrs = self.data.def(self.d_nr).attributes();
            let links: Vec<(u16, String)> = params
                .iter()
                .enumerate()
                .filter(|(i, _)| {
                    attrs.get(*i).is_some_and(|a| {
                        !a.hidden && matches!(a.typedef.base(), crate::data::Type::RefVar(_))
                    })
                })
                .map(|(_, p)| (*p, self.var_name(*p)))
                .collect();
            if !links.is_empty() {
                self.shapes_map(st, |run, g| {
                    for (p, name) in &links {
                        let what = format!("the caller, through the `&` parameter `{name}`,");
                        run.shape_use(&g, g.get(*p), &what);
                    }
                    vec![g]
                });
            }
        }
        let text_or_scalar = |tp: &crate::data::Type| {
            crate::data::is_scalar(tp)
                || matches!(
                    tp.base(),
                    crate::data::Type::Text(_) | crate::data::Type::Void
                )
        };
        let def = self.data.def(self.d_nr);
        let vars = &self.data.body(self.d_nr).variables;
        let hold: Vec<u16> = std::iter::once(RESULT)
            .filter(|_| !text_or_scalar(def.returned()))
            .chain((params.iter().copied()).filter(|p| !text_or_scalar(vars.tp(*p))))
            .collect();
        self.shapes_map(st, |run, g| {
            let heap = || hold.iter().map(|p| g.get(*p));
            let sure = !heap().any(|t| t == Tgt::Unknown) && !g.reaches_unknown(heap());
            let roots: Vec<Tgt> = std::iter::once(g.get(RESULT))
                .chain(g.args.values().copied())
                .chain(params.iter().map(|p| g.get(*p)))
                .collect();
            let unsure = roots.contains(&Tgt::Unknown) || g.reaches_unknown(roots.iter().copied());
            let reached = g.reach(roots.into_iter());
            for n in Self::own_live(&g) {
                if !reached.contains(&n) {
                    let site = g.nodes[n as usize].site;
                    if unsure {
                        run.shape.exit_unsure.insert(site);
                    } else {
                        run.shape.exit_live.insert(site);
                    }
                    if sure {
                        run.shape_displaced_left(&g, n);
                    }
                }
            }
            vec![g]
        });
    }

    /// `@FR-L-CapOwn` at an exit: a store held by nothing but a closure record that another write of
    /// its field displaced (`___oldrec_N`, loft#3803).  The cascade of the struct does not reach that
    /// record, and the joined records, which know the record local alone, read the store as ended by
    /// it.  `LOFT_RECORDS_NO_DISPLACED_LEFT=1` leaves it unjudged.
    fn shape_displaced_left(&mut self, g: &Graph, n: u16) {
        if g.nodes[n as usize].freed != LIVE
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DISPLACED_LEFT").is_some())
        {
            return;
        }
        let here = Tgt::Node(n);
        // (A name of the store, or a record that is in a field still, has its own release.)
        let mut holders = (0..g.nodes.len())
            .filter(|&m| g.nodes[m].freed != FREED && g.nodes[m].slots.values().any(|s| *s == here))
            .peekable();
        let displaced = holders.peek().is_some()
            && !g.names.values().any(|t| *t == here)
            && holders.all(|m| {
                let names = |(v, t): (&u16, &Tgt)| {
                    matches!(t, Tgt::Node(k) if *k as usize == m)
                        && self.var_name(*v).starts_with("___oldrec_")
                };
                g.names.iter().any(names)
            });
        if displaced {
            let what = self.label(g, Tgt::Node(n));
            self.shape_find(
                "leak",
                format!("{what} is live at the exit, held by a closure that another one replaced"),
            );
        }
    }

    /// The nodes of `g` that are this frame's stores (a site, no parameter) and may be live.
    fn own_live(g: &Graph) -> Vec<u16> {
        (0..g.nodes.len())
            .filter(|&n| {
                let node = &g.nodes[n];
                node.freed != FREED && node.param == u16::MAX && node.site != u32::MAX
            })
            .filter_map(|n| u16::try_from(n).ok())
            .collect()
    }

    /// `@FR-O-Buffer` at an exit that answers another store: a store this frame minted into its
    /// hidden return buffer goes back to the caller only through the answer, so on a path whose
    /// answer neither is it nor reaches it, a store still live there is released by nobody
    /// (loft#2727).  Per path, which the joined records cannot be: they read every store a
    /// buffer holds as handed back (`exit`).  An unknown answer judges nothing.
    /// `LOFT_RECORDS_NO_BUFFER_LEFT=1` leaves it unjudged.
    fn shape_buffer_left(&mut self, g: &Graph, answer: Tgt) {
        if answer == Tgt::Unknown
            || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_BUFFER_LEFT").is_some())
        {
            return;
        }
        let attrs = self.data.def(self.d_nr).attributes();
        let buffers: Vec<u16> = self
            .params
            .iter()
            .enumerate()
            .filter(|(i, _)| attrs.get(*i).is_some_and(|a| a.hidden))
            .map(|(_, p)| *p)
            .collect();
        let mut reached = BTreeSet::new();
        let mut todo = vec![answer];
        while let Some(Tgt::Node(n)) = todo.pop() {
            if reached.insert(n) {
                todo.extend(g.nodes[n as usize].slots.values().copied());
            }
        }
        for b in buffers {
            let Tgt::Node(n) = g.get(b) else {
                continue;
            };
            let node = &g.nodes[n as usize];
            if node.freed != LIVE
                || node.param != u16::MAX
                || node.site == u32::MAX
                || reached.contains(&n)
            {
                continue;
            }
            let name = self.var_name(b);
            self.shape_find(
                "leak",
                format!(
                    "the return answers another store, and the store `{name}` made in the \
                     caller's buffer is released by nobody"
                ),
            );
        }
    }

    /// A call through the fn-ref `f`: it reads its record and every capture the record holds.
    pub(super) fn shapes_call_ref(&mut self, st: &mut State, f: u16) {
        if !st.shapes.active() {
            return;
        }
        let what = format!("a call through `{}`", self.var_name(f));
        self.shape.subject = Some(self.var_name(f));
        self.shapes_map(st, |run, g| {
            let t = g.get(f);
            run.shape_use(&g, t, &what);
            if let Tgt::Node(n) = t {
                let slots: Vec<Tgt> = g.nodes[n as usize].slots.values().copied().collect();
                for s in slots {
                    run.shape_use(&g, s, &what);
                }
            }
            vec![g]
        });
        self.shape.subject = None;
    }
}

impl Run<'_> {
    /// A new node of `site` in `g`, with its serial and line kept for the debugging output.
    fn mint(&self, g: &mut Graph, site: u32) -> Tgt {
        let t = g.add(site);
        self.shape.seen.borrow_mut().insert(site);
        // A store of no site (`u32::MAX`) is one the facts cannot name: left out.
        if facts_on() && site != u32::MAX {
            self.shape
                .minted
                .borrow_mut()
                .entry(site)
                .or_insert(self.line);
        }
        if self.shape.explain
            && let Tgt::Node(n) = t
        {
            let serial = self.shape.serial.get() + 1;
            self.shape.serial.set(serial);
            g.meta.born.insert(n, (serial, self.line));
        }
        t
    }

    /// Add an event to `g`'s path (debugging output only).  A `main` event is one a reader of
    /// the source follows: a store made, freed or captured, a source local bound to a store,
    /// a test of a source local; the rest is the lowering's own bookkeeping, shown with
    /// `LOFT_STORE_EXPLAIN_ALL=1`.
    fn note(&self, g: &mut Graph, main: bool, text: impl FnOnce(&Self, &Graph) -> String) {
        if self.shape.explain {
            let t = text(self, g);
            g.meta.path.push((self.line, main, t));
        }
    }

    /// A local the source names (not one the lowering made, nor a loop's counter).
    fn source_local(&self, x: u16) -> bool {
        let vars = &self.data.body(self.d_nr).variables;
        // A tuple member (`member_key`) is its tuple's: a source local where that is.
        let x = if x >= vars.count() && x != RESULT {
            (x & 0x7FF0) >> 4
        } else {
            x
        };
        x < vars.count() && !vars.is_compiler_generated(x) && !vars.name(x).contains('#')
    }

    /// A test the source wrote: every local it reads is a source local.
    fn source_test(&self, v: &Value) -> bool {
        let (mut any, mut all) = (false, true);
        v.walk(&mut |n| {
            if let Value::Var(x) = n {
                any = true;
                all &= self.source_local(*x);
            }
        });
        any && all
    }

    /// Keep the first graph a finding fires on, with its path.
    fn witness(&mut self, kind: &'static str, g: &Graph) {
        if !self.shape.explain {
            return;
        }
        let key = (kind, self.line);
        if self.shape.witness.contains_key(&key) {
            return;
        }
        let all = crate::env_once!(std::env::var_os("LOFT_STORE_EXPLAIN_ALL").is_some());
        let mut out = String::from("\n    a path the code's guards allow:");
        let mut last = 0u32;
        for (line, main, ev) in &g.meta.path {
            if !main && !all {
                continue;
            }
            if *line < last {
                let _ = write!(out, "\n        ── back to line {line}: the next pass");
            }
            if *line == last {
                let _ = write!(out, "\n            {ev}");
            } else {
                let _ = write!(out, "\n      {line:>5} {ev}");
                last = *line;
            }
        }
        let _ = write!(out, "\n    the heap there: {}", self.graph_text(g));
        self.shape.witness.insert(key, out);
    }

    /// What a target names, for a reader: `null`, `?` (unknown), or the node as
    /// `<origin>@<line>#<serial>` — `n_mk@39#1` a store `n_mk` answered at line 39,
    /// `record@42#3` a closure record built at line 42, `copy@47#2` a copy the lowering made —
    /// with `(freed)` once freed.
    fn label(&self, g: &Graph, t: Tgt) -> String {
        let Tgt::Node(n) = t else {
            return if t == Tgt::Null {
                "null".into()
            } else {
                "?".into()
            };
        };
        let node = &g.nodes[n as usize];
        let origin = if node.param != u16::MAX {
            format!("param `{}`", self.var_name(node.param))
        } else if node.site == u32::MAX {
            "store".to_string()
        } else {
            self.origin_of(node.site)
        };
        let born = g
            .meta
            .born
            .get(&n)
            .map_or(String::new(), |(serial, line)| format!("@{line}#{serial}"));
        format!(
            "{origin}{born}{}",
            match node.freed {
                FREED => " (freed)",
                MAYBE => " (maybe freed)",
                KEPT => " (kept by an answer)",
                _ => "",
            }
        )
    }

    /// What made the stores of `site`: the function whose answer it is (`mk`), a closure's
    /// `record`, a `copy` the lowering makes, a `placed` record, or a `new` one.
    fn origin_of(&self, site: u32) -> String {
        if site as usize >= self.sites.len() {
            return "store".to_string();
        }
        if self.cascade_frees(SKey { site, older: false }).is_some() {
            return "record".to_string();
        }
        match self
            .sites
            .get(site as usize)
            .and_then(|s| s.origin.as_ref())
        {
            Some(super::Origin::Call(d)) => {
                let f = self.data.def(*d).name();
                f.strip_prefix("n_").unwrap_or(f).to_string()
            }
            Some(super::Origin::ValueCall(g)) => self.var_name(*g),
            Some(super::Origin::Copy) => "copy".into(),
            Some(super::Origin::Place) => "placed".into(),
            _ => "new".into(),
        }
    }

    /// A store as the facts name it: `<origin>@<line>` for one this function makes (each pass
    /// of a loop makes one, under the one name), `param:<name>` for the caller's.
    fn key_name(&self, (site, param): StoryKey) -> String {
        if param != u16::MAX {
            return format!("param:{}", self.var_name(param));
        }
        let line = self.shape.story.get(&(site, param)).map_or_else(
            || {
                self.shape
                    .minted
                    .borrow()
                    .get(&site)
                    .copied()
                    .unwrap_or(self.line)
            },
            |s| s.line,
        );
        format!("{}@{line}", self.origin_of(site))
    }

    fn node_key(g: &Graph, t: Tgt) -> Option<StoryKey> {
        let Tgt::Node(n) = t else {
            return None;
        };
        let node = &g.nodes[n as usize];
        (node.site != u32::MAX || node.param != u16::MAX).then_some((node.site, node.param))
    }

    /// The store `t` names in `g`, as the facts name it; `?` where the graph does not know it.
    fn store_name(&self, g: &Graph, t: Tgt) -> String {
        Self::node_key(g, t).map_or_else(|| "?".to_string(), |k| self.key_name(k))
    }

    /// The facts of the store `t` names in `g`: none for null, an unknown target, or a store
    /// the graph cannot place.
    fn story_of(&mut self, g: &Graph, t: Tgt) -> Option<&mut Story> {
        let key = Self::node_key(g, t)?;
        let line = if key.1 == u16::MAX {
            self.shape
                .minted
                .borrow()
                .get(&key.0)
                .copied()
                .unwrap_or(self.line)
        } else {
            0
        };
        Some(self.shape.story.entry(key).or_insert_with(|| Story {
            line,
            ..Story::default()
        }))
    }

    /// The name a reader knows for what local `x` names in `g`: `x` where the source names
    /// it, else a source local naming the same store there, else the store itself.
    fn fold(&self, g: &Graph, x: u16) -> String {
        if self.source_local(x) {
            return self.var_name(x);
        }
        let t = g.get(x);
        if !matches!(t, Tgt::Node(_)) {
            return "?".to_string();
        }
        g.names
            .iter()
            .find(|(y, u)| **u == t && **y != RESULT && self.source_local(**y))
            .map_or_else(|| self.store_name(g, t), |(y, _)| self.var_name(*y))
    }

    /// Why the store local `x` names ends where the lowering frees `x`: its source local's
    /// end (`end(w)`); where no source local names it any more, the rebind that left it
    /// (`rebind(first)`: the store `first` named before it was rebound); `temp` for a value no
    /// source local ever named (one made for its statement only).
    fn end_cause(&self, g: &Graph, x: u16) -> String {
        let t = g.get(x);
        if self.source_local(x)
            || g.names
                .iter()
                .any(|(y, u)| *u == t && *y != RESULT && self.source_local(*y))
        {
            return format!("end({})", self.fold(g, x));
        }
        let never_named = Self::node_key(g, t).is_some_and(|k| {
            self.shape.story.get(&k).is_none_or(|s| {
                s.owners.is_empty()
                    && s.views.is_empty()
                    && s.unsure.is_empty()
                    && s.elided.is_empty()
            })
        });
        match t {
            Tgt::Node(n) => g.meta.left.get(&n).map_or_else(
                || if never_named { "temp" } else { "released" }.to_string(),
                |(y, rebind)| {
                    let how = if *rebind { "rebind" } else { "end" };
                    format!("{how}({})", self.var_name(*y))
                },
            ),
            _ => "released".to_string(),
        }
    }

    /// Why a rebind of `x` ends the store it named: `rebind(x)` where the source names `x`; a
    /// lowering temp's rebind ends it as its source holder would (`end_cause`).
    fn rebind_cause(&self, g: &Graph, x: u16) -> String {
        if self.source_local(x) {
            format!("rebind({})", self.var_name(x))
        } else {
            self.end_cause(g, x)
        }
    }

    /// The stores' facts of this walk, one `[state]` value each (`store=… owners=… views=…
    /// unsure=… in=… holds=… ends=<line>:<cause>,… returned`), in the order of the lines that
    /// make them.  A hidden
    /// parameter (a buffer the caller hands in) is the caller's business and left out.
    pub(super) fn story_lines(&self) -> Vec<String> {
        let list = |s: &BTreeSet<String>| s.iter().cloned().collect::<Vec<_>>().join(",");
        let mut rows: Vec<(u32, String)> = Vec::new();
        // A store made and never named, held or ended is a fact too: it is made.
        let mut all = self.shape.story.clone();
        for (site, line) in self.shape.minted.borrow().iter() {
            all.entry((*site, u16::MAX)).or_insert_with(|| Story {
                line: *line,
                ..Story::default()
            });
        }
        for (key, s) in &all {
            if key.1 != u16::MAX && !self.source_local(key.1) {
                continue;
            }
            let mut l = format!("store={}", self.key_name(*key));
            for (key, names) in [
                ("owners", &s.owners),
                ("views", &s.views),
                ("elided", &s.elided),
                ("unsure", &s.unsure),
            ] {
                if !names.is_empty() {
                    let _ = write!(l, " {key}={}", list(names));
                }
            }
            if !s.walks.is_empty() {
                let lines: Vec<String> = s.walks.iter().map(u32::to_string).collect();
                let _ = write!(l, " walks={}", lines.join(","));
            }
            if !s.held_in.is_empty() {
                let _ = write!(l, " in={}", list(&s.held_in));
            }
            if !s.holds.is_empty() {
                let _ = write!(l, " holds={}", list(&s.holds));
            }
            if !s.ends.is_empty() {
                let ends: Vec<String> = s.ends.iter().map(|(n, c)| format!("{n}:{c}")).collect();
                let _ = write!(l, " ends={}", ends.join(","));
            }
            if s.returned {
                let _ = write!(l, " returned");
            }
            rows.push((s.line, l));
        }
        rows.sort();
        rows.into_iter().map(|(_, l)| l).collect()
    }

    /// One graph for a reader: each local and what it names (nulls listed last), then each
    /// record's slots with the local written into each.
    pub(super) fn graph_text(&self, g: &Graph) -> String {
        let mut parts = Vec::new();
        let mut nulls = Vec::new();
        for (k, t) in &g.names {
            match t {
                Tgt::Unknown => {}
                Tgt::Null if *k != RESULT => nulls.push(self.var_name(*k)),
                _ if *k == RESULT => parts.push(format!("<value> = {}", self.label(g, *t))),
                _ => parts.push(format!("{} = {}", self.var_name(*k), self.label(g, *t))),
            }
        }
        for (i, node) in g.nodes.iter().enumerate() {
            if node.slots.is_empty() {
                continue;
            }
            let i = u16::try_from(i).unwrap_or(u16::MAX);
            let slots: Vec<String> = node
                .slots
                .iter()
                .map(|(o, t)| {
                    let from = g
                        .meta
                        .from
                        .get(&(i, *o))
                        .map_or(String::new(), |f| format!(" ({f})"));
                    format!("@{o}{from} = {}", self.label(g, *t))
                })
                .collect();
            parts.push(format!(
                "{} {{{}}}",
                self.label(g, Tgt::Node(i)),
                slots.join(", ")
            ));
        }
        if !nulls.is_empty() {
            parts.push(format!("null: {}", nulls.join(" ")));
        }
        parts.join(";  ")
    }

    /// The trace's lines for a state's graphs: their count, and each graph while there are few.
    pub(super) fn shapes_show(&self, sh: &Shapes) -> String {
        match sh {
            Shapes::Off => String::new(),
            Shapes::Top => "graphs: gave up (more than the cap)".to_string(),
            Shapes::Set(gs) if gs.len() <= 6 => {
                let mut out = format!("graphs[{}]:", gs.len());
                for g in gs {
                    let _ = write!(out, "\n      | {}", self.graph_text(g));
                }
                out
            }
            Shapes::Set(gs) => {
                // Many graphs: name the locals they disagree on, each with its targets.
                let mut seen: BTreeMap<u16, BTreeSet<String>> = BTreeMap::new();
                for g in gs {
                    for (k, t) in &g.names {
                        seen.entry(*k).or_default().insert(self.label(g, *t));
                    }
                }
                let varying: Vec<String> = seen
                    .iter()
                    .filter(|(k, ts)| ts.len() > 1 || gs.iter().any(|g| !g.names.contains_key(k)))
                    .map(|(k, ts)| {
                        let name = if *k == RESULT {
                            "<value>".to_string()
                        } else {
                            self.var_name(*k)
                        };
                        let shown: Vec<&str> = ts.iter().take(4).map(String::as_str).collect();
                        let more = if ts.len() > 4 {
                            format!(", … {} more", ts.len() - 4)
                        } else {
                            String::new()
                        };
                        format!("{name} ∈ {{{}{more}}}", shown.join(", "))
                    })
                    .collect();
                format!(
                    "graphs[{}], differing in: {}",
                    gs.len(),
                    varying.join(";  ")
                )
            }
        }
    }

    /// A test or a value, short, for the path: `first is not ___clos_1`, `i == s`.
    #[expect(clippy::many_single_char_names, reason = "the IR's own short names")]
    fn render(&self, v: &Value) -> String {
        let r = |x: &Value| self.render(x);
        let out = match v.unspan() {
            Value::Var(x) => self.var_name(*x),
            Value::TupleGet(t, i) => format!("{}.{i}", self.var_name(*t)),
            Value::Int(n) => n.to_string(),
            Value::Boolean(b) => b.to_string(),
            Value::Null => "null".into(),
            Value::If(c, t, e) => match (t.unspan(), e.unspan()) {
                (Value::Boolean(false), _) => format!("!{} && {}", r(c), r(e)),
                (_, Value::Boolean(false)) => format!("{} && {}", r(c), r(t)),
                (Value::Boolean(true), _) => format!("{} || {}", r(c), r(e)),
                _ => format!("({} ? {} : {})", r(c), r(t), r(e)),
            },
            Value::Call(d, a) => {
                let arg = |i: usize| a.get(i).map_or_else(String::new, r);
                match self.op_name(*d) {
                    "OpDistinctStore" => format!("{} is not {}", arg(0), arg(1)),
                    "OpRefIsNull" => format!("{} is null", arg(0)),
                    "OpConvBoolFromRef" => format!("{} is set", arg(0)),
                    "OpStoreLive" => format!("{} is live", arg(0)),
                    "OpFnRefClosure" => arg(0),
                    "OpGetDbRef" => format!("{}@{}", arg(0), arg(1)),
                    "OpNot" => format!("!{}", arg(0)),
                    "OpEqInt" => format!("{} == {}", arg(0), arg(1)),
                    "OpNeInt" => format!("{} != {}", arg(0), arg(1)),
                    "OpLtInt" => format!("{} < {}", arg(0), arg(1)),
                    "OpLeInt" => format!("{} <= {}", arg(0), arg(1)),
                    n => {
                        let args: Vec<String> = a.iter().map(r).collect();
                        format!("{}({})", n.strip_prefix("n_").unwrap_or(n), args.join(", "))
                    }
                }
            }
            _ => "…".into(),
        };
        if out.chars().count() > 90 {
            let cut: String = out.chars().take(87).collect();
            format!("{cut}…")
        } else {
            out
        }
    }
}
