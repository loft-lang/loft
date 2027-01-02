// Copyright (c) 2026 Jurjen Stellingwerff
// SPDX-License-Identifier: LGPL-3.0-or-later
// @I60 — Scope & dependency/lifetime tracker (deps)

//! Store records — every store a function can hold: where it is created, which variables
//! hold it, which operations use it, and how each path ends it (doc/claude/STORE_RECORDS.md).
//!
//! Built from the CLOSED program's IR (the end of `compile::close_program`), so the records
//! describe exactly what both backends translate.  **Independence:** nothing here reads a fact
//! the code generator decided from — no `deps`, `skip_free`, `owns_store`, no
//! `return_adopts_fresh_store`.  A callee's answer comes from the callee's own body, through a
//! least-fixpoint summary over the call graph, so a recursive function gets the same answer
//! whichever parser pass read it first.
//!
//! An OBSERVER: it never rewrites IR.  Reached only through
//!   * `LOFT_STORE_TABLE=<fn substring>` — print the records of the matching functions;
//!   * `LOFT_STORE_TRACE=<fn substring>` — print the state after each of their statements;
//!   * `LOFT_OWN_ORACLE=check-records` — report every finding as a `RED` line;
//!   * `LOFT_STORE_PROFILE=1` — the analysis' cost, and the slowest functions.
//!
//! **The analysis.**  One state per program point, joined where paths meet, so its cost
//! grows with the size of the body rather than with the number of paths through it.  A state
//! maps every variable to the stores it MAY point into, and every store to the set of
//! statuses it may have (absent, live, ended, handed on) plus two MUST-holder sets: the
//! variables that hold it on every path where it is live, and on every path where it is
//! ended.  Those sets keep what separate paths would: a free of `x` definitely ends a store
//! only `x` holds whenever it is live, even when `x` is null on other paths, and a second free
//! or a read is a fault only where the variable is known to name the ended store.
//!
//! A store is keyed by its creation SITE, plus one older generation, so a loop that mints
//! every pass sees the previous pass's store when it mints the next.

mod call;
mod decide;
mod ends;
mod eval;
mod hosted;
mod pairs;
mod shapes;
mod terms;
mod unbuilt;

use crate::data::{Data, DefType, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

/// What a variable points into.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Pt {
    /// No store: null, or a value that is not a reference.
    Null,
    /// A store this function created, keyed by its site and generation.
    Store(SKey),
    /// The store a parameter brought in: the caller's, never this function's to end.
    Param(u16),
    /// The record a parameter's slot at this offset names (`h.link`, a stored reference read
    /// off a holder the caller brought in): the caller's, as `Param` is, and a store of its own,
    /// not the holder's (loft#2511).
    Slot(u16, i32),
    /// Something the analysis does not follow (a native's answer, a closure call): no finding
    /// is ever drawn from it.
    Unknown,
}

/// A store: its creation site (an index into `Run::sites`) and whether it is the store
/// that site made most recently (`false`) or the one before (`true`).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
struct SKey {
    site: u32,
    older: bool,
}

/// The slot a store the callee made sits in, in each store a call's answer names
/// (`Run::held_by_answer`): no field's offset, and not `i32::MIN`, an unknown offset.
const HELD_SLOT: i32 = i32::MIN + 1;

/// The statuses a store may have, as bits.
const ABSENT: u8 = 1;
const LIVE: u8 = 2;
const ENDED: u8 = 4;
const HANDED: u8 = 8;

/// What a state knows about one store.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
struct SInfo {
    /// The statuses it may have on the paths reaching this point.
    status: u8,
    /// The variables that point into it on EVERY path where it is live.
    live: BTreeSet<u16>,
    /// Alternatives to `live` (empty: none known): name sets such that on every path where
    /// the store is live, every name of at least one set points into it.  A join of paths
    /// holding it under different names keeps each side's holders (a two-buffer rotation,
    /// `__ref_2 ← __ref_3; __ref_3 ← v`), so freeing each of those names still ends it.
    alts: Vec<BTreeSet<u16>>,
    /// The variables that point into it on EVERY path where it is ended.
    ended: BTreeSet<u16>,
    /// The MAY twin of `ended`: the variables that may point into it on SOME path where it is
    /// ended (`design-stale-names.md`).  In `ended`: a certain second end; in `stale` only: a
    /// possible one; in neither, with the store `LIVE|ENDED`: no finding — the name was rebound
    /// or reset on the paths that ended it.  `None` is every name (unknown: a store ended where
    /// this is not followed), which never silences a finding.
    stale: Option<BTreeSet<u16>>,
    /// The variables whose value, naming this store, was handed on (returned, captured by a
    /// closure that leaves) and that have not been rebound since.  Where one of them is also
    /// in `live`, the store is handed on wherever it is live.
    handed_by: BTreeSet<u16>,
    /// Closure-record variables of which at least one names a record on every path where
    /// it is live (one record per arm of a branch; the frame's "free the capture where no
    /// record was built" leaves it live only there).  A test finding one of them null drops
    /// it; the last one dropped finds this store not live.  Empty: nothing known.
    live_some: BTreeSet<u16>,
    /// The cover: on every path where the key is live, every live store under it is named by
    /// one of these variables (a key standing for several stores — an older generation — too).
    /// A bind adds its name, a rebind drops it, and a holder the cover cannot list (a capture
    /// slot, a record field, a hand-over) makes it `None`, unknown.  A certain free that empties
    /// it leaves the key not live: the names that held it are all freed (design-cover.md).
    cover: Option<BTreeSet<u16>>,
    /// Closure-record variables null on every path where it is live (a record built only
    /// where the capture went into it).  A test finding one of them naming a record then
    /// finds this store not live.
    live_null: BTreeSet<u16>,
    /// The closure-record variables a capture put it into on some path: the candidates for
    /// `live_some` and `live_null`.
    captured_by: BTreeSet<u16>,
}

impl SInfo {
    fn has(&self, bit: u8) -> bool {
        self.status & bit != 0
    }
}

type Pts = BTreeSet<Pt>;

/// A `par` loop's results while its body runs (`State::par_open`): whether they are references
/// (`n_parallel_queue_ref`), the vector it iterates and its worker.
#[derive(Clone, PartialEq, Eq, Debug)]
struct ParQueue {
    refs: bool,
    input: Val,
    worker: u32,
}

#[derive(Clone, PartialEq, Eq, Debug, Default)]
struct State {
    /// A variable missing from the map points nowhere (null).
    vars: BTreeMap<u16, Pts>,
    /// A store missing from the map is absent.
    stores: BTreeMap<SKey, SInfo>,
    /// Per closure record STORE, per capture offset: what the slot holds.  A record holds
    /// its captures from the capture on, and hands them on only when a value naming the
    /// record leaves (`hand_on`): which record owns a capture is a per-run fact
    /// (`@FR-L-CapOne`), and the code generator settles it at each return by emptying the
    /// slots of the records that stay.  Keyed by the store, as the returned record's
    /// variable is nulled before the return.  A slot keeps the captured value whole: its
    /// `corr` stores are live only where the slot names them, as for a variable's read.
    slots: BTreeMap<SKey, BTreeMap<i32, Val>>,
    /// Per record store and offset, the variable a capture was read from, while that
    /// variable still names it: handing the record on hands the capture on through it, as a
    /// capture handed on in place would (`handed_by`).
    slot_src: BTreeMap<SKey, BTreeMap<i32, u16>>,
    /// Per record built inside another store (a fn field): what its capture slots name.
    /// Such a record takes its captures over at the capture; a guarded free reads a slot as
    /// its witness (`OpFreeRefIfDistinct(v, OpGetDbRef(___clos_1, 0))`).
    field_captures: BTreeMap<u16, Pts>,
    /// loft#2889 — record locals a callee that writes their fn field again may have released
    /// (`call_field_rewrites`), on some path here: the local does not name the field's record,
    /// and a record minted in its place can compare equal to it.
    stale_records: BTreeSet<u16>,
    /// Boolean locals whose value this path knows: an ownership flag (`__rbo_<buf>`, a
    /// `__lbo_` displacement flag) written a constant, and read by the guard of a free.
    flags: BTreeMap<u16, bool>,
    /// The hand-off flags (`__hoff_<v>`) whose `v` was emptied since the flag was last written,
    /// on every path here: a hook run on `v` again walks nothing (loft#2983).
    emptied: BTreeSet<u16>,
    /// The `&` variables whose record was copied out, or released by its hook, on some path here
    /// since a whole value was last written over it (loft#3004).
    set_aside: BTreeSet<u16>,
    /// The `&` variables a record was just installed behind, on every path here (`param_install`,
    /// the place held null): it holds no value yet, so the write into it replaces none.
    installed: BTreeSet<u16>,
    /// The `par` loops this path is inside, innermost last, from each `n_parallel_queue…` until
    /// its `n_parallel_buf_drop…`.  The lowering drops a loop's results on every way out of it
    /// (`@FR-O-Complete`, loft#3054), so a join keeps the side with more still open: they were
    /// left standing on that path.
    par_open: Vec<ParQueue>,
    /// Per holder: the stores a reference written into its fields names but does not own
    /// (`@FR-H-RefHome`).  The holder handed to a call reads them.
    points: BTreeMap<u16, Pts>,
    /// Per holder: the parameters whose references were copied into it (`o.items = v`, `v` a
    /// parameter), each parameter starting with itself — the callee half of `points`, which a
    /// caller reads as [`Run::carries`] (`@FR-H-RefHome`, loft#2907).
    carried: BTreeMap<u16, BTreeSet<u16>>,
    /// Per holder: the parameters whose OWN record a reference written into it names
    /// (`m.win = w`, `w` a parameter) — the callee half of a link, which a caller reads as
    /// [`Carries::links`]: the argument's store is then what the holder points at
    /// (`@FR-H-RefHome`, loft#2859).
    linked: BTreeMap<u16, BTreeSet<u16>>,
    /// Variables known to name a record on this path whatever their store: bound from
    /// `OpChildRec` (a field's present child, or a fresh one), until rebound.
    nonnull: BTreeSet<u16>,
    /// Per site, how many stores it minted on this path: a join renames the side that minted
    /// fewer, so a site's current key names one generation on both sides.
    mints: Mints,
    /// Pairs of variables one a plain copy of the other (`k = h`, smaller number first): the
    /// same value until either is bound again, so a test that narrows one narrows both.
    copies: BTreeSet<(u16, u16)>,
    /// The function's closure-record variables (`___clos_N`), the same on every path: the
    /// `live_some` candidates of a store no record captures (`live_some_candidates`).
    records: BTreeSet<u16>,
    /// `(r, h)`: `r` was bound from `OpPlaceRecord(h, …)`, a record built INSIDE the store `h`
    /// names (`@FR-H-RefHome`), until `r` is bound again.  A re-mint of that store
    /// (`OpDatabase(h)` on a live store re-initialises it in place) ends such a record.
    placed: BTreeSet<(u16, u16)>,
    /// The stores whose lease may be settled along the paths reaching here: a drop hook ran on
    /// it (`t_<T>_OpDrop(v)`, a cascade), or a copy took it over (`OpCopyRecord(v, w)`, the
    /// displacement before a rebind: the hook runs on the copy, and the source is freed bare).
    /// One handed to the caller from here may get its hook run a second time there
    /// (`@FR-H-DropOnce`); one freed bare from here has had its hook.
    dropped: BTreeSet<SKey>,
    /// A hook run under `OpDistinctStore(v, w)`: `v`'s store settled except where it is `w`'s,
    /// `(store, every such w around the hook)`.  Returning a `w` then hands on no settled lease.
    dropped_unless: BTreeSet<(SKey, Vec<u16>)>,
    /// `@FR-H-Drop`, the placeholder clause: stores minted into a caller's hidden call buffer
    /// (`OpDatabase(__ref_N)`, the record pool's `@FR-R-Reuse` mint) that no call has answered
    /// on any path reaching here where they are live.  Such a store holds a record nobody built
    /// — the callee answered a store of its own (`fn mk() -> S { s = S { … }; s }`) — so its bare
    /// free skips no hook.  A vector's backing is one too until anything but `reads_no_element`
    /// is given it: `v ?? []` frees an empty vector.  `LOFT_RECORDS_NO_PLACEHOLDER=1` reads every such store as built.
    placeholders: BTreeSet<SKey>,
    /// `@FR-H-Drop`: the ways the function's own return buffer may stand empty here
    /// (`unbuilt.rs`); none where a value was built in it on every path.
    entry_buffer: BTreeSet<unbuilt::Unbuilt>,
    /// `@FR-H-Drop`: the buffers a call delivered a vector of droppables in, on some path here,
    /// whose elements no hook has released since (`unbuilt.rs`).
    owed: BTreeSet<SKey>,
    /// `@FR-H-Drop`: the function's own vector buffer holds droppables this frame put in it, on
    /// some path here, that no hook has released and no copy has taken: its variable
    /// (`unbuilt.rs`).
    held: Option<u16>,
    /// The MUST twin of `dropped`: a hook ran on it on every path reaching here where it is
    /// live (a null side of `if bool(x) drop(x)` does not count against it).
    dropped_must: BTreeSet<SKey>,
    /// [`Self::dropped_must`] since the current loop pass began (the whole body outside a loop),
    /// with the variable each hook ran on: a hook run again through the SAME variable on the same
    /// store, with no join of a later pass between, is the second drop of one value — the check
    /// `dropped_must` cannot make on by default, since a loop's head carries a pass's hooks into
    /// the next, and two names of one store may each guard their hook on the other.
    hooked_this_pass: BTreeSet<(SKey, u16)>,
    /// The stores whose lease a code-generator copy took (`x = y` of a type that owns a
    /// droppable and declares no `OpCopy`), with the copy's variable: the copy is the move it
    /// stands for while the source is freed bare, and a hook run on one of them later is the
    /// second drop of one value (`@FR-H-Lease`).
    lease_copied: BTreeMap<SKey, u16>,
    /// The stores whose struct-enum tag (offset 0) holds a present variant on every path
    /// reaching here where they are live: written a non-zero constant (`OpSetEnum(x, 0, n)`),
    /// as a variant literal mints one.  The absent half of a null test (`tag(x) == 0`) does
    /// not hold for them.
    tagged: BTreeSet<SKey>,
    /// The pair relation (`pairs.rs`): per pair of places an identity test compares, the
    /// combinations of what they name that occur together.
    rel: pairs::Rel,
    /// The graph set beside the records (`shapes.rs`, `LOFT_RECORDS_SHAPES=1`).
    shapes: shapes::Shapes,
}

impl State {
    /// A function's state at its start: nothing named yet, and the graph set's one empty
    /// graph where it is on (`shapes.rs`).
    fn start(def_body: &crate::data::Body) -> State {
        State {
            shapes: shapes::Shapes::start(def_body),
            ..State::default()
        }
    }
}

/// A set that holds a fact about a store on every path where the store is live: kept where
/// both sides hold it, and where only one side does and the store is not live on the other.
fn join_must(a: &State, b: &State, set: impl Fn(&State) -> &BTreeSet<SKey>) -> BTreeSet<SKey> {
    let live =
        |st: &State, k: &SKey| (st.stores.get(k)).is_some_and(|i| i.has(LIVE) || i.has(HANDED));
    let (sa, sb) = (set(a), set(b));
    let mut m: BTreeSet<SKey> = sa.intersection(sb).copied().collect();
    m.extend(sa.iter().filter(|k| !live(b, k)).copied());
    m.extend(sb.iter().filter(|k| !live(a, k)).copied());
    m
}

/// [`State::owed`] of either side, where the store is live on it: a side that tested the buffer
/// null holds nothing a hook is owed for.
fn join_owed(a: &State, b: &State) -> BTreeSet<SKey> {
    let of = |st: &State| -> Vec<SKey> {
        let live = |k: &&SKey| st.stores.get(k).is_some_and(|i| i.has(LIVE));
        st.owed.iter().filter(live).copied().collect()
    };
    of(a).into_iter().chain(of(b)).collect()
}

/// [`join_must`] for [`State::hooked_this_pass`]'s (store, variable) pairs: kept where both sides
/// hold the pair, or where the side without it does not hold the store live.
fn join_hooked(a: &State, b: &State) -> BTreeSet<(SKey, u16)> {
    let live = |st: &State, k: &SKey| st.stores.get(k).is_some_and(|i| i.has(LIVE));
    let (sa, sb) = (&a.hooked_this_pass, &b.hooked_this_pass);
    let mut m: BTreeSet<(SKey, u16)> = sa.intersection(sb).copied().collect();
    m.extend(sa.iter().filter(|(k, _)| !live(b, k)).copied());
    m.extend(sb.iter().filter(|(k, _)| !live(a, k)).copied());
    m
}

/// The stores a code-generator copy took the lease of on either side (`State::lease_copied`).
fn join_lease_copied(a: &State, b: &State) -> BTreeMap<SKey, u16> {
    let mut m = a.lease_copied.clone();
    for (k, c) in &b.lease_copied {
        m.entry(*k).or_insert(*c);
    }
    m
}

/// A site's mint count per path ([`State::mints`]).  Only the ORDER of two sides' counts at a
/// join is read, so two states equal in everything else are equal: a loop's head converges
/// although every pass counts on.
#[derive(Clone, Debug, Default)]
struct Mints(BTreeMap<u32, u32>);

impl PartialEq for Mints {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl Eq for Mints {}

/// `LOFT_RECORDS_NO_GENERATION_ALIGN=1`: a join takes each side's keys as they are.
fn no_generation_align() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_GENERATION_ALIGN").is_some())
}

/// Join two paths after renaming, per site, the side that minted fewer stores there: its
/// current store is the other side's older generation (one arm minted, the other did not).
fn align_generations(a: &State, b: &State) -> Option<(State, State)> {
    if no_generation_align() {
        return None;
    }
    let sites: BTreeSet<u32> = a.mints.0.keys().chain(b.mints.0.keys()).copied().collect();
    let behind = |x: &State, y: &State| -> Vec<u32> {
        sites
            .iter()
            .filter(|s| {
                x.mints.0.get(s).copied().unwrap_or(0) < y.mints.0.get(s).copied().unwrap_or(0)
            })
            .copied()
            .collect()
    };
    let (ra, rb) = (behind(a, b), behind(b, a));
    if ra.is_empty() && rb.is_empty() {
        return None;
    }
    let mut a = a.clone();
    let mut b = b.clone();
    for site in ra {
        demote(&mut a, site);
        a.mints.0.insert(site, b.mints.0[&site]);
    }
    for site in rb {
        demote(&mut b, site);
        b.mints.0.insert(site, a.mints.0[&site]);
    }
    Some((a, b))
}

/// A value: the stores it may point into, and the stores CORRELATED with it — live only on
/// paths where the value names them (a fresh store, or one a variable must-holds).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
struct Val {
    pts: Pts,
    corr: BTreeSet<SKey>,
}

impl Val {
    fn null() -> Self {
        Val {
            pts: [Pt::Null].into(),
            corr: BTreeSet::new(),
        }
    }
    fn unknown() -> Self {
        Val {
            pts: [Pt::Unknown].into(),
            corr: BTreeSet::new(),
        }
    }
}

/// `stale` for store `k` as it ends now: the variables naming it, joined to what an earlier
/// end on another path left (`None` stays `None`).
fn stale_on_end(st: &State, k: SKey, info: &SInfo) -> Option<BTreeSet<u16>> {
    let holders: BTreeSet<u16> = st
        .vars
        .iter()
        .filter(|(_, p)| p.contains(&Pt::Store(k)))
        .map(|(v, _)| *v)
        .collect();
    if info.has(ENDED) {
        info.stale.clone().map(|mut s| {
            s.extend(holders);
            s
        })
    } else {
        Some(holders)
    }
}

/// May `v` point into the ended store `info` on a path where it is ended?  The analysis's own
/// placeholder names always may; `LOFT_RECORDS_NO_STALE_NAMES=1` answers yes for every name.
fn maybe_stale(info: &SInfo, v: u16) -> bool {
    v >= OLD_NAME
        || crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_STALE_NAMES").is_some())
        || info.stale.as_ref().is_none_or(|s| s.contains(&v))
}

fn info_of(st: &State, k: SKey) -> SInfo {
    st.stores.get(&k).cloned().unwrap_or(SInfo {
        status: ABSENT,
        ..Default::default()
    })
}

/// `LOFT_NO_SLOT_HOLDERS=1` (records only): a closure record holding a capture in a slot is no
/// holder of it, as before.
fn slot_holders_off() -> bool {
    static OFF: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *OFF.get_or_init(|| std::env::var_os("LOFT_NO_SLOT_HOLDERS").is_some())
}

/// On a path where `x` names no store: every holder set naming `x` (a variable, or a closure
/// record whose slot holds the store) does not hold here.
fn rule_out_everywhere(st: &mut State, x: u16) {
    for info in st.stores.values_mut() {
        if info.live.contains(&x) || info.alts.iter().any(|a| a.contains(&x)) {
            rule_out_holder(info, x);
            if info.status == 0 {
                info.status = ABSENT;
            }
        }
    }
}

/// The holders one side of a join knows: its alternatives, or its must-holders as one.
fn holder_alts(x: &SInfo) -> Option<Vec<BTreeSet<u16>>> {
    if !x.alts.is_empty() {
        Some(x.alts.clone())
    } else if x.live.is_empty() {
        None
    } else {
        Some(vec![x.live.clone()])
    }
}

/// Alternatives kept minimal: a set holding another adds nothing, one equal to the
/// must-holders says nothing beyond them, and too many are dropped.
fn normal_alts(mut alts: Vec<BTreeSet<u16>>, live: &BTreeSet<u16>) -> Vec<BTreeSet<u16>> {
    alts.sort();
    alts.dedup();
    let keep: Vec<BTreeSet<u16>> = alts
        .iter()
        .filter(|a| !alts.iter().any(|b| b != *a && b.is_subset(a)))
        .cloned()
        .collect();
    if keep.len() < 2 || keep.len() > 6 || keep.iter().any(|a| a == live) {
        Vec::new()
    } else {
        keep
    }
}

/// `v` stops naming the store: it is not a must-holder, nor in any alternative (one left
/// empty leaves nothing known).
fn forget_holder(info: &mut SInfo, v: u16) {
    info.live.remove(&v);
    for a in &mut info.alts {
        a.remove(&v);
    }
    if info.alts.iter().any(BTreeSet::is_empty) {
        info.alts.clear();
    }
}

/// On a path where `x` does not name the store: where `x` must-holds it, or every
/// alternative names `x`, it is not live here; otherwise the alternatives naming `x` drop.
fn rule_out_holder(info: &mut SInfo, x: u16) {
    if !info.has(LIVE) {
        return;
    }
    if info.live.contains(&x) {
        info.status &= !LIVE;
        info.live.clear();
        info.alts.clear();
        return;
    }
    if info.alts.is_empty() {
        return;
    }
    info.alts.retain(|a| !a.contains(&x));
    if info.alts.is_empty() {
        info.status &= !LIVE;
        info.live.clear();
        info.alts.clear();
    } else {
        info.live = info.alts.iter().skip(1).fold(info.alts[0].clone(), |m, a| {
            m.intersection(a).copied().collect()
        });
        let live = info.live.clone();
        info.alts = normal_alts(std::mem::take(&mut info.alts), &live);
    }
}

/// `LOFT_RECORDS_NO_BORROWED_CAPTURE_HOLD=1`: a capture written into a fn field's record hands
/// the store over even where the record's cascade does not release that slot (a borrowed
/// capture, loft#2764), so the frame's missing release reads as the record's.
fn borrowed_capture_hold() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_BORROWED_CAPTURE_HOLD").is_none())
}

/// `LOFT_RECORDS_NO_FIELD_SLOT_PARAM=1`: a parameter's own store written into a slot the cascade
/// of a fn field's record frees is not reported (a borrowed capture whose slot the
/// frame did not find).
fn field_slot_param() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_FIELD_SLOT_PARAM").is_none())
}

/// `LOFT_RECORDS_NO_EXIT_SLOT_HAND=1`: a store written into a slot the cascade of a fn field's
/// record frees, the record read in place, stays the frame's (loft#2889's exit hand-over).
fn exit_slot_hand() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_EXIT_SLOT_HAND").is_none())
}

/// `LOFT_RECORDS_NO_HELPER_LINK=1`: a callee that links an argument's own record into
/// another argument (its result's buffer, a `&` parameter) carries no link to its caller
/// (`Carries::links`, loft#2859).
fn helper_links() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_HELPER_LINK").is_none())
}

/// `LOFT_RECORDS_NO_FIELD_RECORD_HOLDS=1`: a fn field's record is no holder of a store its slot
/// was found to name, and leaves nothing with its host (the records' bisect switch).
fn field_record_holds() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_FIELD_RECORD_HOLDS").is_none())
}

/// `LOFT_RECORDS_NO_FIELD_CAPTURE_FREE=1` — a capture freed through the struct's fn field that
/// holds the closure is not read as a free (`Run::free_field_capture`).
fn field_capture_free() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_FIELD_CAPTURE_FREE").is_some())
}

/// `LOFT_RECORDS_NO_HOSTED_CAPTURE_HOLD=1`: a capture into a fn field's record is taken over
/// even where the captured store holds the record's own host (the records' bisect switch).
fn hosted_capture_hold() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_HOSTED_CAPTURE_HOLD").is_none())
}

/// `LOFT_RECORDS_NO_COPY_ALIAS=1`: a plain copy `k = h` is no alias a narrowing follows (the
/// records' bisect switch).
fn copy_alias() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_COPY_ALIAS").is_none())
}

/// `LOFT_RECORDS_NO_BRANCH_PAIRS=1`: a value branch bound to a local leaves the pairs of that
/// local with a temp one arm hands over as the plain product (`pairs_branch_bound`, the
/// records' bisect switch).
fn branch_pairs_on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_BRANCH_PAIRS").is_none())
}

/// `LOFT_RECORDS_NO_SLOT_NULL=1`: a null written into a capture slot leaves the slot as it was,
/// and a presence test of a slot decides nothing (the records' bisect switch).
fn slot_null() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_SLOT_NULL").is_none())
}

/// The closure-record variables a join asks whether they are non-null wherever store `info`
/// is live (`SInfo::live_some`): those that captured it, or — a store no record captures, one
/// minted only on the runs that also build a record (a loop's pass, L-CapKeep/2357 `record`) —
/// every closure record of the function.  The one seam for the candidates.
fn live_some_candidates(info: &SInfo, st: &State) -> BTreeSet<u16> {
    if info.captured_by.is_empty() && live_some_uncaptured() {
        st.records.clone()
    } else {
        info.captured_by.clone()
    }
}

/// `LOFT_RECORDS_NO_LIVE_SOME_UNCAPTURED=1`: a store no record captures carries no
/// `live_some` (the records' bisect switch).
fn live_some_uncaptured() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_LIVE_SOME_UNCAPTURED").is_none())
}

/// `LOFT_RECORDS_NO_SLOT_SOLE_HOLDER=1`: a store held only in a leaving record's slot is handed
/// on there only where the slot's correlation says so (the records' bisect switch).
fn slot_sole_holder() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_SLOT_SOLE_HOLDER").is_none())
}

/// `LOFT_RECORDS_NO_IDENTITY_TEST_NO_USE=1`: an operand of a store identity test is a use of
/// its store (the records' bisect switch).
fn identity_test_no_use() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_IDENTITY_TEST_NO_USE").is_none())
}

/// `LOFT_RECORDS_NO_LEASE=1`: the records follow no drop lease (`@PLN228` P9) — no
/// `copied-lease` finding.  The lease checks' bisect switch.
pub(super) fn lease_on() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_LEASE").is_some())
}

/// `LOFT_RECORDS_NO_PLACEHOLDER=1`: a store minted into a caller's call buffer is read as a
/// built record even where no call answered it (`State::placeholders`).
fn placeholder_on() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_PLACEHOLDER").is_some())
}

/// `LOFT_RECORDS_NO_COVER=1`: no key keeps a cover, so a free never finds its last holder gone.
fn cover_on() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_COVER").is_some())
}

/// The stores in `pts` gain a holder the cover does not name (a capture slot, a record field,
/// a hand-over): their cover is unknown from here on.
fn uncover_all(st: &mut State, pts: &Pts) {
    for p in pts {
        if let Pt::Store(k) = p
            && let Some(info) = st.stores.get_mut(k)
        {
            info.cover = None;
        }
    }
}

/// `LOFT_RECORDS_NO_GUARDED_REST_REPORTS=1`: a guarded free's stores its witness cannot name
/// end silently (the records' bisect switch).
fn guarded_rest_reports() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_GUARDED_REST_REPORTS").is_none())
}

/// `LOFT_RECORDS_NO_KEEP_DROP_CASCADE=1`: a keep temporary's guarded `OpDropFnRef` cascades
/// nothing, as the emitter's stand-down drop (the records' bisect switch).
fn keep_drop_cascade() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("LOFT_RECORDS_NO_KEEP_DROP_CASCADE").is_none())
}

fn join_info(a: &SInfo, b: &SInfo) -> SInfo {
    let meet = |x: &BTreeSet<u16>, xa: bool, y: &BTreeSet<u16>, ya: bool| match (xa, ya) {
        (true, true) => x.intersection(y).copied().collect(),
        (true, false) => x.clone(),
        (false, true) => y.clone(),
        (false, false) => BTreeSet::new(),
    };
    let both_alts = match (a.has(LIVE), b.has(LIVE)) {
        (true, true) => holder_alts(a).zip(holder_alts(b)),
        _ => None,
    };
    // The names both sides' must-holders share.
    let live = meet(&a.live, a.has(LIVE), &b.live, b.has(LIVE));
    let alts = match (a.has(LIVE), b.has(LIVE)) {
        (true, true) => match both_alts {
            Some((x, y)) => normal_alts(x.into_iter().chain(y).collect(), &live),
            None => Vec::new(),
        },
        (true, false) => a.alts.clone(),
        (false, true) => b.alts.clone(),
        (false, false) => Vec::new(),
    };
    SInfo {
        status: a.status | b.status,
        live,
        alts,
        ended: meet(&a.ended, a.has(ENDED), &b.ended, b.has(ENDED)),
        stale: match (a.has(ENDED), b.has(ENDED)) {
            (true, true) => match (&a.stale, &b.stale) {
                (Some(x), Some(y)) => Some(x.union(y).copied().collect()),
                _ => None,
            },
            (true, false) => a.stale.clone(),
            (false, true) => b.stale.clone(),
            (false, false) => None,
        },
        handed_by: meet(&a.handed_by, a.has(LIVE), &b.handed_by, b.has(LIVE)),
        cover: match (a.has(LIVE), b.has(LIVE)) {
            (true, true) => match (&a.cover, &b.cover) {
                (Some(x), Some(y)) => Some(x.union(y).copied().collect()),
                _ => None,
            },
            (true, false) => a.cover.clone(),
            (false, true) => b.cover.clone(),
            (false, false) => None,
        },
        live_some: BTreeSet::new(),
        live_null: BTreeSet::new(),
        captured_by: a.captured_by.union(&b.captured_by).copied().collect(),
    }
}

/// Site `site`'s current store becomes the older generation (joined with any already there):
/// every name of it is renamed, and a record's slots go with it.  The site then has no
/// current store until its next mint.
fn demote(st: &mut State, site: u32) {
    let cur = SKey { site, older: false };
    let old = SKey { site, older: true };
    if let Some(info) = st.stores.remove(&cur) {
        // No earlier generation live here: a slot correlated with the current store stays
        // correlated with the older key it becomes.
        let old_quiet = !info_of(st, old).has(LIVE);
        // Its tag goes with it: the merged generation holds a present variant where both did.
        let tagged = st.tagged.remove(&cur) && (old_quiet || st.tagged.contains(&old));
        if tagged {
            st.tagged.insert(old);
        } else {
            st.tagged.remove(&old);
        }
        // Its hook state goes with it, as its tag does: the merged generation has had its hook
        // on every path only where both had, and the new one starts with none.
        let must = st.dropped_must.remove(&cur) && (old_quiet || st.dropped_must.contains(&old));
        if must {
            st.dropped_must.insert(old);
        } else {
            st.dropped_must.remove(&old);
        }
        let moved: Vec<u16> = st
            .hooked_this_pass
            .iter()
            .filter(|(k, _)| *k == cur)
            .map(|(_, v)| *v)
            .collect();
        st.hooked_this_pass
            .retain(|(k, v)| *k != cur && (*k != old || moved.contains(v)));
        for v in moved {
            if old_quiet || st.hooked_this_pass.contains(&(old, v)) {
                st.hooked_this_pass.insert((old, v));
            }
        }
        if st.dropped.remove(&cur) {
            st.dropped.insert(old);
        }
        if st.owed.remove(&cur) {
            st.owed.insert(old);
        }
        st.dropped_unless = std::mem::take(&mut st.dropped_unless)
            .into_iter()
            .map(|(k, w)| (if k == cur { old } else { k }, w))
            .collect();
        let merged = match st.stores.get(&old) {
            Some(o) => join_info(o, &info),
            None => info,
        };
        st.stores.insert(old, merged);
        for p in st.vars.values_mut() {
            if p.remove(&Pt::Store(cur)) {
                p.insert(Pt::Store(old));
            }
        }
        // A fn field's record captured the store this site named at its build: that is
        // the older generation now, as for a variable.
        for p in st.field_captures.values_mut() {
            if p.remove(&Pt::Store(cur)) {
                p.insert(Pt::Store(old));
            }
        }
        // A record minted again is a new record: its slots start empty, and the
        // previous generation's move with it.
        for m in st.slots.values_mut() {
            for v in m.values_mut() {
                if v.pts.remove(&Pt::Store(cur)) {
                    v.pts.insert(Pt::Store(old));
                }
                v.corr.remove(&cur);
                if !old_quiet {
                    v.corr.remove(&old);
                }
            }
        }
        if let Some(m) = st.slots.remove(&cur) {
            let into = st.slots.entry(old).or_default();
            for (off, v) in m {
                let x = into.entry(off).or_default();
                x.pts.extend(v.pts);
                x.corr.clear();
            }
        }
    } else {
        // The earlier store ended and its entry with it, on every path here: its hook state is
        // no state of the store minted next.
        st.dropped.remove(&cur);
        st.owed.remove(&cur);
        st.dropped_must.remove(&cur);
        st.dropped_unless.retain(|(k, _)| *k != cur);
        st.hooked_this_pass.retain(|(k, _)| *k != cur);
    }
    pairs::rename(st, cur, old);
}

/// Join the two arms of one branch.  They left the same state, so the arm that minted more at
/// a site holds its newer store under the current key: the other arm's current store is renamed
/// older first.  (Two passes of a loop, or two exits, need no renaming: on each path the current
/// key already names the latest store, and renaming the earlier pass's would name a record that
/// path already released.)
fn join_arms(a: &State, b: &State) -> State {
    if let Some((a, b)) = align_generations(a, b) {
        return join_state(&a, &b);
    }
    join_state(a, b)
}

/// A copy pair survives a join where it was kept on each side.
fn join_copies(a: &State, b: &State) -> BTreeSet<(u16, u16)> {
    a.copies.intersection(&b.copies).copied().collect()
}

#[expect(
    clippy::too_many_lines,
    reason = "the join of every fact a state holds, one per field, read as one lattice operation"
)]
fn join_state(a: &State, b: &State) -> State {
    let null: Pts = [Pt::Null].into();
    let mut vars = BTreeMap::new();
    for k in a.vars.keys().chain(b.vars.keys()) {
        let x = a.vars.get(k).unwrap_or(&null);
        let y = b.vars.get(k).unwrap_or(&null);
        vars.insert(*k, x.union(y).copied().collect());
    }
    let mut stores = BTreeMap::new();
    for k in a.stores.keys().chain(b.stores.keys()) {
        let (ia, ib) = (info_of(a, *k), info_of(b, *k));
        let mut info = join_info(&ia, &ib);
        if info.has(LIVE) {
            // Per side: what it knows, or the records it holds non-null; `None` where the
            // store is not live there.
            let candidates = live_some_candidates(&info, a);
            let side = |st: &State, i: &SInfo| -> Option<BTreeSet<u16>> {
                if !i.has(LIVE) {
                    None
                } else if !i.live_some.is_empty() {
                    Some(i.live_some.clone())
                } else {
                    Some(
                        candidates
                            .iter()
                            .copied()
                            .filter(|w| st.vars.get(w).is_some_and(|p| !p.contains(&Pt::Null)))
                            .collect(),
                    )
                }
            };
            // Per side where it is live: the records null there.
            let nulls = |st: &State, i: &SInfo| -> BTreeSet<u16> {
                let mut n = i.live_null.clone();
                n.extend(
                    info.captured_by
                        .iter()
                        .copied()
                        .filter(|w| !st.vars.contains_key(w)),
                );
                n
            };
            info.live_null = match (ia.has(LIVE), ib.has(LIVE)) {
                (true, true) => nulls(a, &ia)
                    .intersection(&nulls(b, &ib))
                    .copied()
                    .collect(),
                (true, false) => nulls(a, &ia),
                (false, true) => nulls(b, &ib),
                (false, false) => BTreeSet::new(),
            };
            info.live_some = match (side(a, &ia), side(b, &ib)) {
                (Some(x), Some(y)) if !x.is_empty() && !y.is_empty() => {
                    x.union(&y).copied().collect()
                }
                (Some(x), None) | (None, Some(x)) => x,
                _ => BTreeSet::new(),
            };
        }
        stores.insert(*k, info);
    }
    let flags = a
        .flags
        .iter()
        .filter(|(k, v)| b.flags.get(k) == Some(v))
        .map(|(k, v)| (*k, *v))
        .collect();
    let (slots, slot_src, field_captures) = join_slots(a, b);
    let mut points: BTreeMap<u16, Pts> = a.points.clone();
    for (w, p) in &b.points {
        points.entry(*w).or_default().extend(p.iter().copied());
    }
    let mut carried = a.carried.clone();
    for (w, p) in &b.carried {
        carried.entry(*w).or_default().extend(p.iter().copied());
    }
    let mut linked = a.linked.clone();
    for (w, p) in &b.linked {
        linked.entry(*w).or_default().extend(p.iter().copied());
    }
    State {
        carried,
        linked,
        vars,
        stores,
        slots,
        slot_src,
        field_captures,
        stale_records: a.stale_records.union(&b.stale_records).copied().collect(),
        flags,
        emptied: a.emptied.intersection(&b.emptied).copied().collect(),
        set_aside: a.set_aside.union(&b.set_aside).copied().collect(),
        installed: a.installed.intersection(&b.installed).copied().collect(),
        par_open: if a.par_open.len() < b.par_open.len() {
            b.par_open.clone()
        } else {
            a.par_open.clone()
        },
        points,
        nonnull: a.nonnull.intersection(&b.nonnull).copied().collect(),
        copies: join_copies(a, b),
        records: a.records.union(&b.records).copied().collect(),
        placed: a.placed.union(&b.placed).copied().collect(),
        dropped: a.dropped.union(&b.dropped).copied().collect(),
        dropped_unless: a.dropped_unless.union(&b.dropped_unless).cloned().collect(),
        lease_copied: join_lease_copied(a, b),
        dropped_must: join_must(a, b, |st| &st.dropped_must),
        placeholders: join_must(a, b, |st| &st.placeholders),
        entry_buffer: a.entry_buffer.union(&b.entry_buffer).copied().collect(),
        owed: join_owed(a, b),
        held: unbuilt::held_on(a).or(unbuilt::held_on(b)),
        hooked_this_pass: join_hooked(a, b),
        tagged: join_must(a, b, |st| &st.tagged),
        mints: a.mints.clone(),
        rel: pairs::join_rel(a, b),
        shapes: shapes::join(&a.shapes, &b.shapes),
    }
}

/// The graph set's part of one function's run (`shapes.rs`): its findings, whether a state
/// gave up, and the most graphs one state held.
struct ShapeOut {
    lines: Vec<String>,
    /// Each store's facts (`shapes::facts_on`), for `Definition::store_facts`.
    facts: Vec<String>,
    top: bool,
    top_at: Option<(u32, bool)>,
    /// The records' findings the graphs vetoed (`ShapeRun::vetoes`).
    vetoed: Vec<String>,
    max: usize,
    shadowed: usize,
}

/// The closure records' part of a state: slots, their source variables, fn-field captures.
type SlotParts = (
    BTreeMap<SKey, BTreeMap<i32, Val>>,
    BTreeMap<SKey, BTreeMap<i32, u16>>,
    BTreeMap<u16, Pts>,
);

/// The closure records' part of a join: the slots, their source variables (kept where both
/// sides agree) and the fn-field captures.
fn join_slots(a: &State, b: &State) -> SlotParts {
    // A record that does not exist on one side (never minted on that path) holds nothing there:
    // that side's slot map is stale and does not widen the other side's.
    let exists = |st: &State, k: &SKey| info_of(st, *k).status & (LIVE | ENDED) != 0;
    let mut slots = a.slots.clone();
    slots.retain(|k, _| exists(a, k) || !b.slots.contains_key(k) || !exists(b, k));
    for (k, m) in &b.slots {
        if !exists(b, k) && a.slots.contains_key(k) && exists(a, k) {
            continue;
        }
        let Some(into) = slots.get_mut(k) else {
            slots.insert(*k, m.clone());
            continue;
        };
        for (off, v) in m {
            match into.get_mut(off) {
                Some(x) => {
                    x.pts.extend(v.pts.iter().copied());
                    // A store stays correlated with the slot where it is on both sides.
                    x.corr = x.corr.intersection(&v.corr).copied().collect();
                }
                None => {
                    into.insert(*off, v.clone());
                }
            }
        }
    }
    let mut field_captures = a.field_captures.clone();
    for (w, p) in &b.field_captures {
        field_captures
            .entry(*w)
            .or_default()
            .extend(p.iter().copied());
    }
    let mut slot_src = a.slot_src.clone();
    for (k, m) in &b.slot_src {
        let into = slot_src.entry(*k).or_default();
        for (off, x) in m {
            match into.get(off) {
                Some(y) if y != x => {
                    into.remove(off);
                }
                _ => {
                    into.insert(*off, *x);
                }
            }
        }
    }
    (slots, slot_src, field_captures)
}

/// Join two outcomes, where `None` is "no path".
fn join_opt_arms(a: Option<State>, b: Option<State>) -> Option<State> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) => Some(join_arms(&a, &b)),
    }
}

fn join_opt(a: Option<State>, b: Option<State>) -> Option<State> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some(a), Some(b)) => Some(join_state(&a, &b)),
    }
}

/// Join the outcomes of two arms: the states, and their values (a store stays correlated
/// with the value when, in each arm, it is either correlated there or not live).
fn join_out(a: Option<(State, Val)>, b: Option<(State, Val)>) -> Option<(State, Val)> {
    match (a, b) {
        (None, x) | (x, None) => x,
        (Some((sa, va)), Some((sb, vb))) => {
            let corr = va
                .corr
                .union(&vb.corr)
                .copied()
                .filter(|k| {
                    (va.corr.contains(k) || !info_of(&sa, *k).has(LIVE))
                        && (vb.corr.contains(k) || !info_of(&sb, *k).has(LIVE))
                })
                .collect();
            let pts = va.pts.union(&vb.pts).copied().collect();
            Some((join_arms(&sa, &sb), Val { pts, corr }))
        }
    }
}

/// How a store comes into being.
#[derive(Clone, Debug)]
enum Origin {
    /// `OpDatabase` into a variable.
    Mint,
    /// `OpDatabase` into the i-th parameter where it is null: a function that fills the buffer
    /// it was handed mints one of its own only when it was handed none.
    MintInto(u16),
    /// A call to a function whose answer is a store of its own.
    Call(u32),
    /// An assignment the code generator lowers as a copy into a store of the variable's
    /// own (`bind_lowering`).
    Copy,
    /// `OpPlaceRecord` with a null host: the record is the root of a fresh store, which
    /// `OpFreeRecordIn` releases whole (`@FR-R-Place`).
    Place,
    /// A store the answer of a call to this function holds in a record's slot, which the
    /// callee made (`Run::held_by_answer`).
    Held(u32),
    /// A keyed collection a call through the function value in this variable answers: a
    /// store of its own, or one of the call's arguments' stores (@PLN239 P4 S7).
    ValueCall(u16),
}

/// What one run of a function answers: its summary, and whether some return answers a store
/// whose slots hold a store the function made (`Run::holds`).
#[derive(Clone, Copy)]
struct Answer {
    summary: Summary,
    holds: bool,
    /// Some return answers null.
    null: bool,
}

/// Join one run's answer into the fixpoint's state (`analyse_all`): whether either changed.  An
/// imprecise run answers `Unknown` and holds nothing it can name.
fn settle(
    sum: &mut BTreeMap<u32, Summary>,
    holds: &mut BTreeSet<u32>,
    nulls: &mut BTreeSet<u32>,
    d: u32,
    answer: Answer,
    imprecise: bool,
) -> bool {
    let new = if imprecise {
        Summary::Unknown
    } else {
        sum[&d].join(answer.summary)
    };
    let mut changed = new != sum[&d];
    sum.insert(d, new);
    if answer.holds && !imprecise && holds.insert(d) {
        changed = true;
    }
    if answer.null && !imprecise && nulls.insert(d) {
        changed = true;
    }
    changed
}

/// A function's answer, as its callers see it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Summary {
    /// Not yet known (the fixpoint's start), or the function returns no store.
    Bottom,
    /// A store the function created and hands over.
    Fresh,
    /// The store the i-th argument brought in.
    Arg(u16),
    /// Fresh on some paths, the i-th argument's store on others.
    Join(u16),
    /// One of several arguments' stores, a bit per argument index (`if c { a } else { b }`, a
    /// recursion that swaps its arguments).
    Args(u32),
    /// The i-th argument's store where the argument names one, a fresh store where it is null:
    /// a function filling the buffer it is handed (`OpDatabase` mints only on null).
    Buf(u16),
    /// The record the i-th argument's slot at this offset names: the caller's, borrowed.
    Slot(u16, i32),
    /// Fresh on some paths, the record the i-th argument's slot names on others
    /// (`h.link ?? S { … }`).
    JoinSlot(u16, i32),
    /// The hidden buffer (the first index) filled — a fresh store where the caller handed it
    /// null — on some paths, the second argument's store on others: `if … { return P { … }; } p`
    /// (loft#2677).  Read as `Unknown`, a dropped answer the callee minted was followed by
    /// nothing, and its leak went unreported.
    BufArg(u16, u16),
    /// Not followed.
    Unknown,
}

impl Summary {
    fn join(self, other: Summary) -> Summary {
        use Summary::{Arg, Args, Bottom, Buf, BufArg, Fresh, Join, JoinSlot, Slot, Unknown};
        let bit = |i: u16| if i < 32 { Some(1u32 << i) } else { None };
        // Every rule naming an argument index names ONE index on both sides (or collects them
        // in `Args`): the answer does not depend on the order the returns are met in.
        match (self, other) {
            (Bottom, x) | (x, Bottom) => x,
            (a, b) if a == b => a,
            (Arg(i), Arg(j)) => match (bit(i), bit(j)) {
                (Some(a), Some(b)) => Args(a | b),
                _ => Unknown,
            },
            (Args(m), Arg(i)) | (Arg(i), Args(m)) => bit(i).map_or(Unknown, |b| Args(m | b)),
            (Args(a), Args(b)) => Args(a | b),
            (Buf(i), Arg(j)) | (Arg(j), Buf(i)) if i == j => Buf(i),
            (Fresh, Arg(i) | Buf(i) | Join(i)) | (Arg(i) | Buf(i) | Join(i), Fresh) => Join(i),
            (Join(i), Arg(j) | Buf(j)) | (Arg(j) | Buf(j), Join(i)) if i == j => Join(i),
            (Buf(b), Arg(a)) | (Arg(a), Buf(b)) if b != a && buf_arg_summary() => BufArg(b, a),
            (BufArg(b, a), Buf(c)) | (Buf(c), BufArg(b, a)) if b == c => BufArg(b, a),
            // The buffer handed back as it came is the buffer, as `Buf(i)` with `Arg(i)` says: a
            // callee whose literal arms build into the buffer and one arm answers a parameter
            // returns the mint, the buffer and the parameter, and in whichever order they are
            // met — the two arguments collected in `Args` first — the answer is `BufArg`.
            (BufArg(b, a), Arg(c)) | (Arg(c), BufArg(b, a)) if c == a || c == b => BufArg(b, a),
            (BufArg(b, a), Args(m)) | (Args(m), BufArg(b, a))
                if bit(a).zip(bit(b)).is_some_and(|(x, y)| m & !(x | y) == 0) =>
            {
                BufArg(b, a)
            }
            (Buf(b), Args(m)) | (Args(m), Buf(b))
                if buf_arg_summary()
                    && bit(b).is_some_and(|y| m & y != 0 && (m & !y).is_power_of_two()) =>
            {
                let rest = m & !bit(b).unwrap_or(0);
                BufArg(b, rest.trailing_zeros() as u16)
            }
            (Fresh, Slot(i, o) | JoinSlot(i, o)) | (Slot(i, o) | JoinSlot(i, o), Fresh) => {
                JoinSlot(i, o)
            }
            (JoinSlot(i, o), Slot(j, p)) | (Slot(j, p), JoinSlot(i, o)) if (i, o) == (j, p) => {
                JoinSlot(i, o)
            }
            _ => Unknown,
        }
    }
}

/// `LOFT_RECORDS_NO_BUF_ARG=1` reads a callee answering its buffer or an argument as `Unknown`
/// (no `Summary::BufArg`).
fn buf_arg_summary() -> bool {
    !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_BUF_ARG").is_some())
}

/// What a callee carries out of its arguments, per function, beside its answer.
#[derive(Default)]
struct Carries {
    /// `@FR-H-RefHome` — the `(from, to)` argument positions it copies references between
    /// (`Run::carries_out`).
    pairs: BTreeMap<u32, BTreeSet<(u16, u16)>>,
    /// `@FR-G-Own` — for a generator yielding fn values, the argument positions whose stores
    /// a yield hands the consumer (`yield p`, `Run::yields_out`): the closure record its
    /// CALLER built, which each advance answers and the consumer releases (loft#2909).
    yields: BTreeMap<u32, BTreeSet<u16>>,
    /// `@FR-H-RefHome` — the `(from, to)` argument positions where argument `to` leaves the
    /// callee holding a reference to argument `from`'s own record (`Run::links_out`): a helper
    /// that links its argument into its result's buffer (`fn made(w: Win) -> Mesh {
    /// w.mesh(9) }`) or into a `&` parameter (loft#2859).
    links: BTreeMap<u32, BTreeSet<(u16, u16)>>,
}

impl Carries {
    fn new() -> Self {
        Self::default()
    }

    /// Adds what one run of `d` found; a callee's carries only grow.  True when any is new.
    fn grow(
        &mut self,
        d: u32,
        pairs: BTreeSet<(u16, u16)>,
        yields: BTreeSet<u16>,
        links: BTreeSet<(u16, u16)>,
    ) -> bool {
        let mut changed = false;
        let entry = self.pairs.entry(d).or_default();
        for c in pairs {
            changed |= entry.insert(c);
        }
        let entry = self.yields.entry(d).or_default();
        for y in yields {
            changed |= entry.insert(y);
        }
        let entry = self.links.entry(d).or_default();
        for l in links {
            changed |= entry.insert(l);
        }
        changed
    }
}

/// `@FR-H-RefHome` — the references the record a call made in `buffer` holds.  A bind of the
/// answer to the buffer's own variable (`h = f(s, h)`) forgets what the variable held before
/// it; these are what it holds after.
#[derive(Clone)]
struct Refill {
    buffer: u16,
    points: Option<Pts>,
    carried: Option<BTreeSet<u16>>,
    linked: Option<BTreeSet<u16>>,
}

impl Refill {
    fn put_back(&self, st: &mut State) {
        if let Some(p) = &self.points {
            st.points.insert(self.buffer, p.clone());
        }
        if let Some(c) = &self.carried {
            st.carried.insert(self.buffer, c.clone());
        }
        if let Some(l) = &self.linked {
            st.linked.insert(self.buffer, l.clone());
        }
    }
}

/// One record per creation site.
#[derive(Clone, Default)]
struct SiteRec {
    origin: Option<Origin>,
    /// The line the site is first met at (`Run::site`), for a reader.
    line: u32,
    holders: BTreeSet<u16>,
    uses: BTreeSet<String>,
    ends: BTreeSet<String>,
    /// The cursor an ADVANCE site (`OpCoroutineNext`) steps: `OpCoroutineExhausted(g)` says
    /// its latest answer was null (`decide`).
    advances: Option<u16>,
    /// A generator call's frame: what the arguments its yields hand over named at the call
    /// (`Carries::yields`), which each advance of the cursor answers (loft#2909).
    yields: Pts,
    /// A vector literal's backing: what it holds is what is put in it (`State::placeholders`).
    backing: bool,
    /// The empty store a collection's null gives it (`null_init_mints`): it holds what is put in it
    /// too, and a path that puts nothing there owes no hook.
    of_null: bool,
}

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Finding {
    kind: &'static str,
    site: u32,
    detail: String,
}

/// The ops the analysis gives a meaning to, resolved once.
struct Ops {
    database: u32,
    copy_record: u32,
    set_child_rec: u32,
    coro_retain: u32,
    free_ref: u32,
    free_if_distinct: u32,
    set_dbref: u32,
    ref_is_null: u32,
    vector_is_null: u32,
    distinct: u32,
    fnref_closure: u32,
    get_dbref: u32,
    ref_present: u32,
    place: u32,
    evacuate: u32,
    get_field: u32,
    free_in: u32,
    store_live: u32,
    not: u32,
    coro_exhausted: u32,
    unconditional: BTreeSet<u32>,
    conditional: BTreeSet<u32>,
    text_free: u32,
    /// The functions some body takes as a value, read once where a check first asks.
    taken_as_values: std::cell::OnceCell<Vec<u32>>,
}

impl Ops {
    fn new(data: &Data) -> Self {
        let s = data.op_sets();
        Ops {
            database: data.def_nr("OpDatabase"),
            copy_record: data.def_nr("OpCopyRecord"),
            set_child_rec: data.def_nr("OpSetChildRec"),
            coro_retain: data.def_nr("OpCoroutineRetain"),
            free_ref: data.def_nr("OpFreeRef"),
            free_if_distinct: data.def_nr("OpFreeRefIfDistinct"),
            set_dbref: data.def_nr("OpSetDbRef"),
            ref_is_null: data.def_nr("OpRefIsNull"),
            vector_is_null: data.def_nr("OpVectorIsNull"),
            distinct: data.def_nr("OpDistinctStore"),
            fnref_closure: data.def_nr("OpFnRefClosure"),
            get_dbref: data.def_nr("OpGetDbRef"),
            ref_present: data.def_nr("OpConvBoolFromRef"),
            place: data.def_nr("OpPlaceRecord"),
            evacuate: data.def_nr("OpEvacuate"),
            get_field: data.def_nr("OpGetField"),
            free_in: data.def_nr("OpFreeRecordIn"),
            store_live: data.def_nr("OpStoreLive"),
            not: data.def_nr("OpNot"),
            coro_exhausted: data.def_nr("OpCoroutineExhausted"),
            unconditional: s.unconditional_ref_frees.iter().copied().collect(),
            conditional: s.conditional_ref_frees.iter().copied().collect(),
            text_free: s.text_free,
            taken_as_values: std::cell::OnceCell::new(),
        }
    }
}

/// The passes a loop may take before it is marked imprecise.
const LOOP_PASSES: usize = 30;

/// The passes of a loop analysed one by one, each from the state the one before left, before
/// the head joins them (`LOFT_RECORDS_PEEL`; 1 is the old single first pass).  A defect that
/// needs a store from an earlier pass to meet one from a later pass (a buffer rotated through
/// two passes, freed by the third) shows only on a pass the head has not yet joined.
fn peeled_passes() -> usize {
    static N: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *N.get_or_init(|| {
        std::env::var("LOFT_RECORDS_PEEL")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(3)
            .max(1)
    })
}

/// A tuple local's MEMBER is followed as a variable of its own: its key is the tuple's
/// variable and the member index packed above every real variable number.  A tuple whose
/// number or width does not fit is not followed (its members read as unknown, as before).
const MEMBER_BASE: u16 = 0x8000;

/// The name an `ended` set keeps for a variable that freed the store and was then reset.
const FREED_NAME: u16 = 0xFFFE;

/// The name a reassignment parks the store it displaces under while the new value is built.
const OLD_NAME: u16 = 0xFFFC;

fn member_key(t: u16, i: u16) -> Option<u16> {
    (t < 0x0800 && i < 16).then_some(MEMBER_BASE | (t << 4) | i)
}

/// The keys the members of tuple local `t` can have.
fn member_keys(t: u16) -> impl Iterator<Item = u16> {
    (0..16).filter_map(move |i| member_key(t, i))
}

/// The evaluation steps one function may take before it is marked imprecise.
const STEP_BUDGET: usize = 4_000_000;

#[derive(Clone)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "five independent facts of one walk (imprecise, traced, member_tuple, releasing, identity_operand): no two are states of one thing"
)]
struct Run<'a> {
    data: &'a Data,
    ops: &'a Ops,
    summaries: &'a BTreeMap<u32, Summary>,
    /// `@FR-L-CapOwn` — the functions whose answer holds, in a record's slot, a store the
    /// function made (a closure's capture in a returned payload): the caller's cascade of the
    /// answer is what releases it (`Run::held_by_answer`).
    holds: &'a BTreeSet<u32>,
    /// The functions some return of which answers null: what a `-> T?` allows and the body
    /// never does is no path of the caller's.
    nulls: &'a BTreeSet<u32>,
    /// `@FR-H-RefHome` — per callee, the `(from, to)` argument positions whose references it
    /// copies from one argument into another (`Run::carries_out`, loft#2907).
    carries: &'a Carries,
    /// This function's own `(from, to)` pairs, gathered at its exits.
    carries_out: BTreeSet<(u16, u16)>,
    /// This generator's own argument positions a yield hands over (`Carries::yields`).
    yields_out: BTreeSet<u16>,
    /// This function's own `(from, to)` links, gathered at its exits (`Carries::links`).
    links_out: BTreeSet<(u16, u16)>,
    d_nr: u32,
    /// `@PLN239` P1c — the closure records of a Confined or OneHolder build: no other name
    /// takes one over, so a null one holds nothing in its slots (`decide.rs`).
    plain_records: BTreeSet<u16>,
    /// Creation site per IR node address: stable while the body is not rewritten.
    site_of: BTreeMap<usize, u32>,
    sites: Vec<SiteRec>,
    /// Each finding with the source line of the statement where it was first seen (0: before
    /// any line marker).  The line is no part of the finding's identity, so a finding seen again
    /// on a later pass or path stays one.
    findings: BTreeMap<Finding, u32>,
    /// The line of the last `Line` marker the walk passed.
    line: u32,
    /// The values the enclosing sequences hold while their later statements run (a block's
    /// value waits across the frees the scope pass places after it): a store one names is
    /// still reachable, through the local the block's value is bound to (`normalize`).
    pending: Vec<Pts>,
    /// Where each store first ended: its line and the free that ended it, for the re-free and
    /// use-after-end findings to name.  Beside the state, not in it: a fact about the walk.
    end_lines: BTreeMap<SKey, (u32, String)>,
    /// The ended generations a re-mint made of a store records were placed in
    /// (`remint_ends_placed`): a reference to one written into a field is a use after its end.
    reminted: BTreeSet<SKey>,
    /// The records a keyed `OpDatabase` just ended — the containers whose field its name
    /// views ([`Run::keyed_remint_container`]) — for the graphs' twin of that re-mint, which
    /// runs after the records have moved them to the ended generation.
    keyed_ended: Vec<u16>,
    /// Per local, the records whose INLINE field it is bound to somewhere in the body
    /// (`x = OpGetField(r, …)`): the containers a keyed re-mint of `x` clears
    /// ([`Run::keyed_remint_container`]).
    field_views: BTreeMap<u16, BTreeSet<u16>>,
    /// The owners an escape move took on some path (`capture_takeover::ESCAPE_MOVE`): a re-mint
    /// of one ends no alias of its store — the names holding it are the closure that took it.
    escape_moved: BTreeSet<u16>,
    /// The scope of the block or loop being read.  An inlined call's body carries the scope of
    /// the block it stands in, so its end is no scope's.
    block_scope: u16,
    /// The `OpDistinctStore(v, w)` tests whose THEN branch is being read, `(v, w)`.
    distinct_guards: Vec<(u16, u16)>,
    /// The return temp the node about to be read answers into: set at its bind, handed down to
    /// the value of a block and the arms of an `if`, and dropped by every other node
    /// ([`Run::read_into`]).
    answers_into: Option<u16>,
    /// The function's return buffer, where its type runs a hook (`unbuilt.rs`).
    buffer: Option<u16>,
    /// The function's return buffer, where it is a vector whose elements run a hook.
    vector_buffer: Option<u16>,
    /// The statement just read is a guarded drop hook (`unbuilt.rs`): a clear right after it is
    /// the scope end's own.
    after_hook: bool,
    /// The slots the closure build being read has handed a store to (`Run::place_taken`).
    taken: (u16, Vec<(i32, SKey)>),
    /// The struct and field each closure record built in a field stands in.
    hosted_in: BTreeMap<u16, (u16, i32)>,
    /// The stores the closures in a struct's fields hold: the struct, the field, the store, and
    /// whether that closure's record releases it.
    fields_took: Vec<(u16, i32, SKey, bool)>,
    /// The function's answer, joined over every return.
    answer: Answer,
    /// The analysis lost track somewhere (a construct it does not follow, or its budget):
    /// the function draws no findings and answers `Unknown`.
    imprecise: bool,
    /// `LOFT_STORE_TRACE` names this function: print the state after each statement.
    traced: bool,
    /// Inside a `fn_ref_field_reset` or `fn_ref_field_set` block: a fn field is being written.
    /// Inside a `walk switch` block: filling a walk's copy (`OpReplaceKeyed(src, copy)`)
    /// replaces no collection a walk is on — the walk is still on its source until the
    /// switch ends (`@FR-I-Replace`).
    in_walk_switch: u32,
    in_field_reset: u32,
    steps: usize,
    /// Per enclosing loop: the state that leaves it (`break`) and that starts its next pass
    /// (`continue`).
    loops: Vec<(Option<State>, Option<State>)>,
    /// The parameter variables, in order.
    params: Vec<u16>,
    /// The `Set` nodes (by address) that are their variable's FIRST assignment in emission
    /// order, which is the order the code generator claims slots in.
    first_sets: BTreeSet<usize>,
    /// Variables a first-assignment MOVE made never-free during code generation: the code
    /// generator drops their later `OpFreeRef`.
    moved_away: BTreeSet<u16>,
    /// The tuple local a branch's TAIL literals bind the members of, while its value runs
    /// (`m = match k { 1 => (S { … }, 1), _ => (S { … }, 2) }`); cleared inside call arguments.
    tuple_target: Option<u16>,
    /// The call through a function value that a `__lift_N` temp is bound to: the temp releases the
    /// answer, so it is a store of its own also where the target is known.
    lift_call: Option<*const Value>,
    /// Each reassignment's lowering (by `Set` address), decided once per run.
    rebinds: BTreeMap<usize, crate::bind_lowering::ReBind>,
    /// The free nodes after which the code generator resets their variable to null: every
    /// `OpFreeRef` of a variable, and an `OpFreeRefIfDistinct` of a variable an EARLIER
    /// reassignment freed before its build (`owned_reassigned`) or of a lift temporary
    /// (`Codegen::generate_call`, @PLN118, loft#2385).
    resets: BTreeSet<usize>,
    /// The guarded frees of one variable against another, after which the code generator resets
    /// the variable where the free ran (`Codegen::generate_call`, `@FR-O-NoDiverge`).
    cond_resets: BTreeSet<usize>,
    /// The `OpCoroutineRetain` leaf calls of a `Set` right-hand side (`@FR-G-Hold`,
    /// `scopes::handles`): each mints a hold of its own for the destination (including inside an
    /// `if` / `match` branch), whereas a retain passed straight to a generator call is the
    /// callee's hold.
    retain_binds: BTreeSet<usize>,
    /// The `OpDropFnRef(f)` nodes inside the emitter's stand-down guard
    /// (`if OpDistinctStore(OpFnRefClosure(f), …)`, `get_free_vars::fnref_stand_down`): the
    /// fn-ref's own release, which runs only for a closure no local record releases, so its
    /// cascade is never the one a local record's captures end by.
    standdown_drops: BTreeSet<usize>,
    /// The closure-record variables (`___clos_N`) the body releases itself (`OpFreeRef`): only
    /// while one of those names a record is the record's own release its cascade.
    released_records: BTreeSet<u16>,
    /// Per fn-ref variable, the closure record its build names (`g = { …; FnRef(_, w) }`).
    fn_record: BTreeMap<u16, u16>,
    /// @C180 — the sites of the argument stores a factory's closure shares (`captured_params`):
    /// a fn-ref names them so a call through it reads them, but its own release frees its
    /// closure record, never them.
    factory_shared: BTreeSet<u32>,
    /// `@FR-L-CapOwn` — the sites of the stores a record copy shares with its source because a
    /// closure in it captured them (`Run::share_closure_captures`, loft#2879).  The heap graphs
    /// do not follow a copy into its closures' captures, so they veto no finding about one.
    copy_shared: BTreeSet<u32>,
    /// `@FR-L-CapOwn` (loft#2961) — what the cascade of a record copied from another frees: the
    /// slots its source's does, by the copy's site.  `None` where a source's is unknown.
    copied_cascades: BTreeMap<u32, Option<BTreeSet<i32>>>,
    /// The work references whose record a literal was built in and copied into a field, by the
    /// variable that field is rooted at: a closure built there ends with that variable.
    placed_in: BTreeMap<u16, BTreeSet<u16>>,
    /// `@FR-G-Own` — the sites of the stores an advance answers because the generator yields
    /// what an argument brought in (`Carries::yields`, loft#2909).  The heap graphs do not
    /// follow a cursor into the arguments its frame holds, so they veto no finding about one.
    yield_shared: BTreeSet<u32>,
    /// The sites of the stores a tuple value hands on (`eval`'s `Value::Tuple`, no tuple local
    /// taking it).  `@FR-L-CapOwn` — the heap graphs do not follow a tuple's members (the
    /// value register reads unknown there), so they veto no finding about such a store.
    tuple_handed: BTreeSet<u32>,
    /// The local each member of an exit's own answer was written from (`__ret_tail_1 = (c, 1)`).
    /// Between that bind and the return only releases run, so the local names the member's store
    /// there: a store that `c` alone holds on some run (`c = if m { s } else { g }`) is answered.
    answer_source: BTreeMap<u16, u16>,
    /// `@FR-H-FreeTwice` — the findings the release of a frame stopped at a yield made
    /// (`Run::stop_at_yield`).  The heap graphs follow no such stop, so they veto none of them.
    stop_found: BTreeSet<Finding>,
    /// loft#2831 — per fn-ref variable, the stores it reaches through a factory's capture: a
    /// borrow, never its own record.  A store can be one fn-ref's own closure record (a fresh
    /// fn answer, `fn_fresh_sites`) and another's borrow, so this is per holder.
    fn_borrowed: BTreeMap<u16, BTreeSet<SKey>>,
    /// @C180 — the fn-refs bound to a call that made its closure over a fn-ref of this frame, by
    /// the captured one, with the names bound to either and the lambdas each may hold there.
    fn_over: ends::Takers,
    /// `@FR-B-Ref-Write` — the last whole write through a link the records read (`link_write`):
    /// the link, its target and whether the write released the target's old store.  The bind
    /// that made it hands it to the graphs (`Run::shapes_link_write`) after it binds the link.
    link_written: Option<(u16, u16, bool)>,
    /// loft#2831 — the sites of closure records a callee built and answered (`Summary::Fresh`
    /// of a fn answer): the fn-ref bound to one owns it, whatever factory later shares it.
    fn_fresh_sites: BTreeSet<u32>,
    /// loft#2831 — the calls (by node) whose fresh fn answer is bound to a fn-ref this function
    /// hands to a factory's captured parameter: the only place a borrow of that closure record
    /// can exist, so the only answers read as a store of their own.
    fn_fresh_calls: BTreeSet<usize>,
    /// The closure records that leave the frame: the function returns their fn-ref, or the
    /// record is built inside another store (a fn field).  Such a record adopts what it
    /// captures (`@FR-L-CapOwn`); every other record only holds it.
    leaving: BTreeSet<u16>,
    /// The compiler temporaries the function frees (`OpFreeRef`, or `OpFreeRefIfDistinct` against
    /// the variable that may have taken the store: a lift, a literal's work-ref, a staged copy):
    /// each still owns the record it holds, wherever a reference to it is written.
    freed_temps: BTreeSet<u16>,
    /// `@FR-H-RefHome` — the element temporaries (`_elm_1 = OpNewRecord(v, …)`) and the
    /// variable each is an element of: a reference written into an element is held by its
    /// collection, which a copy hands on (`Run::holder_root`).  Only a temporary bound to one
    /// collection, from the IR's own binds.
    elem_hosts: BTreeMap<u16, u16>,
    /// What the last call left in the buffer it was handed (`@FR-H-RefHome`).
    refilled: Option<Refill>,
    /// `@FR-H-RefHome` — the findings of a stored reference: one leaving the frame
    /// (`leaving_points`) and one read through its holder after its record ended
    /// (`use_points`).  The heap graphs follow no stored reference, so they veto none of them —
    /// a read of the holder at that line is one they judge clean.  `LOFT_RECORDS_VETO_POINT_READS=1`
    /// lets them veto the reads again.
    points_found: BTreeSet<Finding>,
    /// A release read through a capture slot that holds its value inline
    /// (`Run::release_through_inline_slot`).  The heap graphs follow no slot's storage form,
    /// so they veto none of them.
    inline_slot_found: BTreeSet<Finding>,
    /// A closure record's cascade that frees a capture relayed from its frame's own closure
    /// (`Run::report_cascade_param_ends`).  The heap graphs do not follow a store reached through
    /// the closure parameter, so they veto none of them.
    relay_end_found: BTreeSet<Finding>,
    /// A sibling argument's view into a record a callee's whole write replaces
    /// (`Run::sibling_views_of_written`): the write releases the old record inside a store that
    /// lives on, and the heap graphs follow stores, not the records within one, so they veto
    /// none of them.  Nor do they follow a closure a callee writes through its `&` parameter
    /// (`Run::closures_written`), whose leak is kept here too.
    sibling_write_found: BTreeSet<Finding>,
    /// A function breaking its contract with its caller: a body a call through a function value
    /// reaches answering a store a parameter holds (`Run::value_answer`, `@FR-O-Opaque`), a
    /// return buffer holding a record of another definition (`Run::buffer_answer`,
    /// `@FR-F-Ret`).  The fault is the caller's, in another frame, which the heap graphs of
    /// this one do not follow, so they veto none of them.
    caller_contract_found: BTreeSet<Finding>,
    /// Exits reached with a `par` loop's results standing (`State::par_open`): a buffer, which
    /// the heap graphs do not follow, so they veto none of them.
    par_left_found: BTreeSet<Finding>,
    /// A tuple literal met as a MEMBER of an enclosing tuple's value (the tail of a
    /// `tuple_member_move` block): its stores are that member's, not handed on.
    member_tuple: bool,
    /// The call whose arguments are being read releases them, or tests one before its release
    /// (`OpFreeRef`, a null test, a cascade with no `drop` hook): it reads no record a stored
    /// reference in them names (`use_points`).
    releasing: bool,
    /// Is the value being read an operand of a store identity test (`OpDistinctStore`)?  A
    /// fn-ref's closure asked for there (`OpFnRefClosure(f)`) is a reference compared, no read
    /// of the record it names.
    identity_operand: bool,
    /// The pairs of places this function's identity tests compare (`pairs.rs`).
    pairs: BTreeSet<(pairs::Place, pairs::Place)>,
    /// The graph set's part of the walk (`shapes.rs`).
    shape: shapes::ShapeRun,
}

impl Run<'_> {
    /// `@FR-F-ParamHeap`, implemented as a move (`variants`): a moved variant `f@mv<mask>` is
    /// handed the store of each parameter its mask names, so that store is the frame's own —
    /// made at entry, released on every exit that does not answer it, an answer that is fresh
    /// to the caller — in the records and in the heap graphs alike.  A nullable one may be null.
    fn own_moved_params(&mut self, st: &mut State) {
        let def = self.data.def(self.d_nr);
        let def_body = self.data.body(self.d_nr);
        let mask = def.moved_params();
        if mask == 0 {
            return;
        }
        let line = def.position().line;
        for (i, &p) in self.params.clone().iter().enumerate() {
            if i >= 64 || mask & (1 << i) == 0 {
                continue;
            }
            let site = self.sites.len() as u32;
            self.sites.push(SiteRec {
                origin: Some(Origin::Mint),
                line,
                ..Default::default()
            });
            let k = Self::fresh(st, site);
            if let Some(info) = st.stores.get_mut(&k) {
                info.live.insert(p);
                if let Some(c) = info.cover.as_mut() {
                    c.insert(p);
                }
            }
            let mut pts: Pts = [Pt::Store(k)].into();
            if matches!(def_body.variables.tp(p), crate::data::Type::Optional(_)) {
                pts.insert(Pt::Null);
            }
            st.vars.insert(p, pts);
            st.shapes.own_param(p, site);
        }
    }

    fn site(&mut self, node: &Value, origin: Origin) -> u32 {
        self.site_at(std::ptr::from_ref(node) as usize, origin)
    }

    /// A site no store is made at, for a finding about the function's own answer: it names
    /// the line and no origin.
    fn note_site(&mut self) -> u32 {
        let s = self.sites.len() as u32;
        self.sites.push(SiteRec {
            line: self.line,
            ..Default::default()
        });
        s
    }

    /// [`Self::site`] by a key of the caller's choosing: an IR node's address, or one beside
    /// it for a second store the same node makes.
    fn site_at(&mut self, key: usize, origin: Origin) -> u32 {
        if let Some(&s) = self.site_of.get(&key) {
            return s;
        }
        let s = self.sites.len() as u32;
        self.sites.push(SiteRec {
            origin: Some(origin),
            line: self.line,
            ..Default::default()
        });
        self.site_of.insert(key, s);
        s
    }

    /// A finding the heap graphs may not veto, because they do not follow what it is about:
    /// a store a factory's closure shares (@C180), one a tuple value handed on
    /// (`tuple_handed`), or one the release of a frame stopped at a yield made.
    fn unvetoable(&self, f: &Finding) -> bool {
        self.factory_shared.contains(&f.site)
            || self.copy_shared.contains(&f.site)
            || self.yield_shared.contains(&f.site)
            || self.stop_found.contains(f)
            || self.points_found.contains(f)
            || self.inline_slot_found.contains(f)
            || self.relay_end_found.contains(f)
            || self.sibling_write_found.contains(f)
            || self.caller_contract_found.contains(f)
            || self.par_left_found.contains(f)
            || (f.kind != "leak" && self.tuple_handed.contains(&f.site))
    }

    /// `@FR-B-Name` — the label of the variable [`Self::var_name`] names (a followed tuple
    /// member's holder for a member key): what a test of a compiler prefix reads, empty for a
    /// name the program wrote and for the placeholder keys.
    fn var_label(&self, v: u16) -> &str {
        let vars = &self.data.body(self.d_nr).variables;
        if v == FREED_NAME || v == FREED_NAME - 1 {
            ""
        } else if v >= MEMBER_BASE {
            vars.label((v & !MEMBER_BASE) >> 4)
        } else {
            vars.label(v)
        }
    }

    fn var_name(&self, v: u16) -> String {
        if v == FREED_NAME {
            return "a freed name".to_string();
        }
        if v == FREED_NAME - 1 {
            return "the copy's source".to_string();
        }
        if v >= MEMBER_BASE {
            let (t, i) = ((v & !MEMBER_BASE) >> 4, v & 15);
            return format!("{}.{i}", self.data.body(self.d_nr).variables.name(t));
        }
        self.data.body(self.d_nr).variables.name(v).to_string()
    }

    /// The members of tuple local `t` this state follows, with what each names.
    fn members(st: &State, t: u16) -> Vec<(u16, Pts)> {
        let Some(lo) = member_key(t, 0) else {
            return Vec::new();
        };
        st.vars
            .range(lo..=lo | 15)
            .map(|(k, p)| (*k, p.clone()))
            .collect()
    }

    /// The variable a free or a read of `v` names: a variable, or a followed tuple member
    /// (`OpFreeRef(t.1)`).
    fn named_var(st: &State, v: &Value) -> Option<u16> {
        match v.unspan() {
            Value::Var(x) => Some(*x),
            Value::TupleGet(t, i) => member_key(*t, *i).filter(|k| st.vars.contains_key(k)),
            _ => None,
        }
    }

    /// ` (ended at line L by its free)` for a store whose first end the walk saw.
    fn ended_note(&self, k: SKey) -> String {
        self.end_lines
            .get(&k)
            .map(|(line, by)| {
                if *line == 0 {
                    format!(" (ended by {by})")
                } else {
                    format!(" (ended at line {line} by {by})")
                }
            })
            .unwrap_or_default()
    }

    /// Is `d` a generator: a loft function with a body answering a handle?  Its call answers a
    /// frame of its own (`@FR-G-Hold`).
    fn is_generator(&self, d: u32) -> bool {
        let def = self.data.def(d);
        let def_body = self.data.body(d);
        self.data.loft_defined(d)
            && !matches!(def_body.code.unspan(), Value::Null)
            && matches!(def.returned.base(), crate::data::Type::Iterator(..))
    }

    fn find(&mut self, kind: &'static str, site: u32, detail: String) {
        // A generator's frame is followed to its releases — two, or a read after one — but not
        // through a hand-on into a field, an element, a tuple or another generator, whose
        // cascade releases it: a frame still live at an exit is no leak the records can judge.
        if kind == "leak"
            && let Some(SiteRec {
                origin: Some(Origin::Call(d)),
                ..
            }) = self.sites.get(site as usize)
            && self.is_generator(*d)
        {
            return;
        }
        let line = self.line;
        self.findings
            .entry(Finding { kind, site, detail })
            .or_insert(line);
    }

    fn pts(st: &State, v: u16) -> Pts {
        st.vars
            .get(&v)
            .cloned()
            .unwrap_or_else(|| [Pt::Null].into())
    }

    fn stores_of(p: &Pts) -> Vec<SKey> {
        p.iter()
            .filter_map(|x| if let Pt::Store(k) = x { Some(*k) } else { None })
            .collect()
    }

    /// The value of reading `v`.
    fn read(st: &State, v: u16) -> Val {
        let pts = Self::pts(st, v);
        let single = pts.len() == 1;
        // A key that joins a live generation and an ended one (`demote`) is correlated with a
        // name the live part holds, and not with any other: a may-stale name reads the end.
        let corr = Self::stores_of(&pts)
            .into_iter()
            .filter(|k| {
                let info = info_of(st, *k);
                info.live.contains(&v) || (single && !(info.has(ENDED) && info.has(LIVE)))
            })
            .collect();
        Val { pts, corr }
    }

    /// Bind `v` to `val`.  A live store only `v` named is left unreachable: a leak.
    fn bind(&mut self, st: &mut State, v: u16, val: &Val) {
        // A scalar local holds no store: `n = r` through a `&integer` link copies the value out
        // of the record, and reading `n` later reads nothing that record's end touches.
        let none = Val::null();
        let function = &self.data.body(self.d_nr).variables;
        let val = if v < function.count() && crate::data::is_scalar(function.tp(v)) {
            &none
        } else {
            val
        };
        st.copies.retain(|&(a, b)| a != v && b != v);
        pairs::forget_var(st, v);
        for k in Self::stores_of(&Self::pts(st, v)) {
            let info = info_of(st, k);
            if info.has(LIVE)
                && info.live.contains(&v)
                && !st
                    .vars
                    .iter()
                    .any(|(&w, p)| w != v && p.contains(&Pt::Store(k)))
                && !val.pts.contains(&Pt::Store(k))
                && !st
                    .slots
                    .values()
                    .any(|m| m.values().any(|v| v.pts.contains(&Pt::Store(k))))
            {
                let name = self.var_name(v);
                self.find(
                    "leak",
                    k.site,
                    format!("`{name}` is rebound while it holds the only reference"),
                );
            }
        }
        for info in st.stores.values_mut() {
            forget_holder(info, v);
            if let Some(c) = info.cover.as_mut() {
                c.remove(&v);
            }
            info.ended.remove(&v);
            if let Some(sn) = info.stale.as_mut() {
                sn.remove(&v);
            }
            info.handed_by.remove(&v);
            if info.live_some.contains(&v) {
                info.live_some.clear();
            }
            info.live_null.remove(&v);
        }
        st.field_captures.remove(&v);
        st.nonnull.remove(&v);
        for m in st.slot_src.values_mut() {
            m.retain(|_, x| *x != v);
        }
        st.points.remove(&v);
        st.carried.remove(&v);
        st.linked.remove(&v);
        let single = val.pts.len() == 1;
        for k in Self::stores_of(&val.pts) {
            self.sites[k.site as usize].holders.insert(v);
            if let Some(info) = st.stores.get_mut(&k) {
                if let Some(c) = info.cover.as_mut() {
                    c.insert(v);
                }
                if (single || val.corr.contains(&k)) && info.status & LIVE != 0 {
                    info.live.insert(v);
                    for a in &mut info.alts {
                        a.insert(v);
                    }
                }
                // Not where the value was read from a name the store's LIVE part holds: a key
                // can join two generations of one site (a loop's re-mint demotes the live one
                // onto an ended one), and an alias of the live name names the live record.
                if single
                    && info.status & ENDED != 0
                    && !(info.status & LIVE != 0 && val.corr.contains(&k))
                {
                    info.ended.insert(v);
                }
                // An alias made after the end points into it wherever it is ended.
                if info.status & ENDED != 0
                    && let Some(sn) = info.stale.as_mut()
                {
                    sn.insert(v);
                }
            }
        }
        if val.pts.len() == 1 && val.pts.contains(&Pt::Null) {
            st.vars.remove(&v);
        } else {
            st.vars.insert(v, val.pts.clone());
        }
    }

    /// A fresh store at `site`: the previous one from this site moves to the older
    /// generation (joined with any already there).
    fn fresh(st: &mut State, site: u32) -> SKey {
        let cur = SKey { site, older: false };
        demote(st, site);
        *st.mints.0.entry(site).or_default() += 1;
        st.stores.insert(
            cur,
            SInfo {
                status: LIVE,
                cover: cover_on().then(BTreeSet::new),
                ..Default::default()
            },
        );
        cur
    }

    /// A read of `v` that goes through the store it names.
    fn use_var(&mut self, st: &State, v: u16, how: &str) {
        self.use_stores(st, v, how, false);
    }

    /// [`Self::use_var`] for a fn-ref's own operation: the stores it only borrows through a
    /// factory's capture are not read (@C180).
    fn use_var_except_borrowed(&mut self, st: &State, v: u16, how: &str) {
        self.use_stores(st, v, how, true);
    }

    fn use_stores(&mut self, st: &State, v: u16, how: &str, own_only: bool) {
        for k in Self::stores_of(&Self::pts(st, v)) {
            if own_only && self.borrowed_by(v, k) {
                continue;
            }
            self.sites[k.site as usize].uses.insert(how.to_string());
            let info = info_of(st, k);
            // …or a name that MAY still point into a store ended on every path: on the path where
            // it does, the read finds the freed store (`bl` viewing `b`, read by `b`'s own rebind
            // after its displaced free).  Only a KNOWN stale set counts here — an unknown one
            // names every variable.  `LOFT_RECORDS_NO_STALE_READS=1` reads `ended` alone.
            let stale_read = !info.has(LIVE)
                && info.stale.as_ref().is_some_and(|s| s.contains(&v))
                && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_STALE_READS").is_some());
            if info.has(ENDED) && (info.ended.contains(&v) || stale_read) {
                let name = self.var_name(v);
                self.find(
                    "use-after-end",
                    k.site,
                    format!(
                        "`{name}` is read by {how} after its store was freed{}",
                        self.ended_note(k)
                    ),
                );
            }
        }
    }

    /// A holder read by a call reads the records its stored references name: one freed on
    /// every path is read after its end (`@FR-H-RefHome`).
    fn use_points(&mut self, st: &State, h: u16) {
        for k in Self::stores_of(&st.points.get(&h).cloned().unwrap_or_default()) {
            let info = info_of(st, k);
            if info.has(ENDED) && !info.has(LIVE) {
                let name = self.var_name(h);
                let detail = format!(
                    "`{name}` is read by a call after a record its reference names was freed"
                );
                if self.traced {
                    eprintln!("[store-trace]   read of `{name}` names ended {k:?}");
                }
                if !crate::env_once!(std::env::var_os("LOFT_RECORDS_VETO_POINT_READS").is_some()) {
                    self.points_found.insert(Finding {
                        kind: "use-after-end",
                        site: k.site,
                        detail: detail.clone(),
                    });
                }
                self.find("use-after-end", k.site, detail);
            }
        }
    }
}
/// Does `LOFT_STORE_TRACE` ask for the walk of function `name`?
fn traced(name: &str) -> bool {
    static TRACE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    TRACE
        .get_or_init(|| std::env::var("LOFT_STORE_TRACE").ok())
        .as_deref()
        .is_some_and(|f| name.contains(f))
}

/// The `OpCoroutineRetain` leaf calls of a bind's value, through its branches and block tails
/// (`Run::retain_binds`, `@FR-G-Hold`).
fn mark_retain_leaves(rhs: &Value, retain: u32, out: &mut BTreeSet<usize>) {
    let inner = rhs.unspan();
    match inner {
        Value::If(_, t, e) => {
            mark_retain_leaves(t, retain, out);
            mark_retain_leaves(e, retain, out);
        }
        Value::Block(bl) => {
            if let Some(tail) = bl.operators.last() {
                mark_retain_leaves(tail, retain, out);
            }
        }
        Value::Insert(ops) => {
            if let Some(tail) = ops.last() {
                mark_retain_leaves(tail, retain, out);
            }
        }
        Value::Call(op, _) if *op == retain => {
            out.insert(std::ptr::from_ref(inner) as usize);
        }
        _ => {}
    }
}

/// Run one function's body; its answer, findings and records.
#[expect(
    clippy::too_many_lines,
    reason = "the walk's state is one struct literal, a line per field, before the walk itself"
)]
fn run_fn<'a>(
    data: &'a Data,
    ops: &'a Ops,
    summaries: &'a BTreeMap<u32, Summary>,
    holds: &'a BTreeSet<u32>,
    nulls: &'a BTreeSet<u32>,
    carries: &'a Carries,
    d_nr: u32,
) -> Run<'a> {
    let def = data.def(d_nr);
    let def_body = data.body(d_nr);
    let params = def_body.variables.arguments();
    let mut st = State::start(def_body);
    for &p in &params {
        st.vars.insert(p, [Pt::Param(p)].into());
        st.carried.insert(p, [p].into());
    }
    st.records = (0..def_body.variables.count())
        .filter(|&v| def_body.variables.label(v).starts_with("___clos_"))
        .collect();
    let plain_records = crate::scopes::closure_classes(data, &def_body.variables, &def_body.code)
        .into_iter()
        .filter(|&(_, k)| {
            matches!(
                k,
                crate::scopes::ClosureClass::Confined | crate::scopes::ClosureClass::OneHolder
            )
        })
        .map(|(r, _)| r)
        .collect();
    let mut run = Run {
        pending: Vec::new(),
        data,
        ops,
        summaries,
        holds,
        nulls,
        carries,
        carries_out: BTreeSet::new(),
        yields_out: BTreeSet::new(),
        links_out: BTreeSet::new(),
        d_nr,
        plain_records,
        site_of: BTreeMap::new(),
        sites: Vec::new(),
        findings: BTreeMap::new(),
        line: 0,
        end_lines: BTreeMap::new(),
        reminted: BTreeSet::new(),
        keyed_ended: Vec::new(),
        field_views: BTreeMap::new(),
        escape_moved: BTreeSet::new(),
        block_scope: u16::MAX,
        distinct_guards: Vec::new(),
        answers_into: None,
        buffer: None,
        vector_buffer: None,
        after_hook: false,
        taken: (u16::MAX, Vec::new()),
        hosted_in: BTreeMap::new(),
        fields_took: Vec::new(),
        answer: Answer {
            summary: Summary::Bottom,
            holds: false,
            null: false,
        },
        imprecise: false,
        in_field_reset: 0,
        in_walk_switch: 0,
        traced: traced(def.name()),
        steps: 0,
        loops: Vec::new(),
        params,
        first_sets: BTreeSet::new(),
        moved_away: BTreeSet::new(),
        tuple_target: None,
        lift_call: None,
        rebinds: BTreeMap::new(),
        resets: BTreeSet::new(),
        cond_resets: BTreeSet::new(),
        retain_binds: BTreeSet::new(),
        standdown_drops: BTreeSet::new(),
        released_records: BTreeSet::new(),
        fn_record: BTreeMap::new(),
        factory_shared: BTreeSet::new(),
        copy_shared: BTreeSet::new(),
        copied_cascades: BTreeMap::new(),
        placed_in: BTreeMap::new(),
        yield_shared: BTreeSet::new(),
        tuple_handed: BTreeSet::new(),
        answer_source: BTreeMap::new(),
        stop_found: BTreeSet::new(),
        fn_borrowed: BTreeMap::new(),
        fn_over: BTreeMap::new(),
        link_written: None,
        fn_fresh_sites: BTreeSet::new(),
        fn_fresh_calls: BTreeSet::new(),
        leaving: BTreeSet::new(),
        freed_temps: BTreeSet::new(),
        elem_hosts: BTreeMap::new(),
        refilled: None,
        points_found: BTreeSet::new(),
        inline_slot_found: BTreeSet::new(),
        relay_end_found: BTreeSet::new(),
        sibling_write_found: BTreeSet::new(),
        caller_contract_found: BTreeSet::new(),
        par_left_found: BTreeSet::new(),
        member_tuple: false,
        releasing: false,
        identity_operand: false,
        pairs: BTreeSet::new(),
        shape: shapes::ShapeRun::for_fn(def.name()),
    };
    run.buffer = run.hooked_buffer();
    run.vector_buffer = run.hooked_vector_buffer();
    if run.buffer.is_some() {
        st.entry_buffer.insert(unbuilt::Unbuilt::Nothing);
    }
    let body = def_body.code.clone();
    run.par_rows_unhooked(&body);
    run.pairs = run.pair_places(&body);
    run.elem_hosts = run.element_hosts(&body);
    // loft#2831 — the fn-ref locals handed to a factory's captured parameter, then the calls
    // bound to one of them.
    let mut handed: BTreeSet<u16> = BTreeSet::new();
    body.walk(&mut |n| {
        if let Value::Call(f, args) = n {
            for i in crate::capture_takeover::captured_params(data, *f) {
                if let Some(Value::Var(v)) = args.get(i).map(Value::unspan)
                    && matches!(
                        def_body.variables.tp(*v).base(),
                        crate::data::Type::Function(..)
                    )
                {
                    handed.insert(*v);
                }
            }
        }
    });
    run.fn_over = ends::made_over(&body, data, &def_body.variables);
    // And every call whose closure is the caller's, bound, called through or handed
    // on: the assignment that displaces it, or the frame, releases it
    // (`scopes::displaced_closure`).  `LOFT_RECORDS_NO_DISPLACED_FN=1` follows none of them.
    let follow_own = !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_DISPLACED_FN").is_some());
    body.walk(&mut |n| {
        let own = match n {
            Value::Set(x, val) if handed.contains(x) => val.unspan(),
            Value::Call(..)
                if follow_own
                    && crate::scopes::answer_is_the_callers(n, &def_body.variables, data) =>
            {
                n
            }
            _ => return,
        };
        if let Value::Call(..) = own {
            run.fn_fresh_calls.insert(std::ptr::from_ref(own) as usize);
        }
    });
    // One pass in emission order: which assignments are first, each reassignment's lowering,
    // and the frees the code generator follows with a reset to null.
    let mut seen: BTreeSet<u16> = run.params.iter().copied().collect();
    let mut owned_reassigned: BTreeSet<u16> = BTreeSet::new();
    let vars = &def_body.variables;
    body.walk(&mut |n| {
        let at = std::ptr::from_ref(n) as usize;
        match n {
            // A handle retained into a field (`OpSetDbRef(r, f, OpCoroutineRetain(g))`, a
            // stored generator) is the field's own hold, as one bound to a variable is.
            Value::Call(op, a) if *op == ops.set_dbref && a.len() == 3 => {
                mark_retain_leaves(&a[2], ops.coro_retain, &mut run.retain_binds);
            }
            Value::Set(x, val) => {
                mark_retain_leaves(val, ops.coro_retain, &mut run.retain_binds);
                // `x = OpGetField(r, …)`: `x` views an INLINE field of `r`, in `r`'s store (a
                // stored reference, `OpGetDbRef`, names another store).
                if let Value::Call(op, a) = val.unspan()
                    && *op == ops.get_field
                    && let Some(Value::Var(r)) = a.first().map(Value::unspan)
                {
                    run.field_views.entry(*x).or_default().insert(*r);
                }
                if seen.insert(*x) {
                    run.first_sets.insert(at);
                } else {
                    let rb = crate::bind_lowering::re_bind(data, d_nr, vars, *x, val);
                    if rb.displaces_owned() {
                        owned_reassigned.insert(*x);
                    }
                    run.rebinds.insert(at, rb);
                }
            }
            // The interpreter resets after EVERY `OpFreeRef` of a variable unless
            // `LOFT_NO_FREE_RESET` (`Codegen::generate_call`, the twin of this test).
            Value::Call(op, args)
                if (*op == ops.free_ref || *op == ops.free_if_distinct)
                    && let Some(Value::Var(x)) = args.first().map(Value::unspan)
                    && (owned_reassigned.contains(x)
                        || vars.is_lift_temp(*x)
                        || (*op == ops.free_ref && !crate::keys::free_reset_off())) =>
            {
                run.resets.insert(at);
                if *op == ops.free_ref && vars.is_compiler_generated(*x) {
                    run.freed_temps.insert(*x);
                }
            }
            // …and after a guarded free of one variable against another, where the free ran
            // (`LOFT_NO_GUARDED_FREE_RESET`, the twin of `Codegen::generate_call`'s test).
            Value::Call(op, args)
                if *op == ops.free_if_distinct
                    && matches!(args.first().map(Value::unspan), Some(Value::Var(_)))
                    && matches!(args.get(1).map(Value::unspan), Some(Value::Var(_)))
                    && !crate::keys::guarded_free_reset_off() =>
            {
                run.cond_resets.insert(at);
                if let Some(Value::Var(x)) = args.first().map(Value::unspan)
                    && vars.is_compiler_generated(*x)
                {
                    run.freed_temps.insert(*x);
                }
            }
            _ => {}
        }
    });
    standdown_drops(data, vars, &body, &mut Vec::new(), &mut run.standdown_drops);
    released_records(data, vars, &body, &mut run.released_records);
    closure_records(data, vars, &body, &mut run.fn_record, &mut run.leaving);
    run.own_moved_params(&mut st);
    if let Some((mut s, value)) = run.eval(&body, st) {
        run.answer_with(&s, &value.pts);
        run.leaving(&s, &value, Run::tail_var(&body));
        Run::hand_on(&mut s, &value);
        run.exit(&mut s, "the end of the function");
    }
    run
}

/// The closure records a body builds: per fn-ref variable the record its build names, and the
/// records built inside another store (`w = OpChildRec(…)`, a fn field), whose host decides
/// their life.  A record the function returns is not among them: it holds its captures until
/// it leaves, and `hand_on` hands them on with it.
/// The closure-record variables (`___clos_N`) the body releases itself (`Run::released_records`).
fn released_records(
    data: &Data,
    vars: &crate::variables::Function,
    body: &Value,
    out: &mut BTreeSet<u16>,
) {
    let free_op = data.def_nr("OpFreeRef");
    body.walk(&mut |n| {
        if let Value::Call(op, a) = n.unspan()
            && *op == free_op
            && let Some(Value::Var(v)) = a.first().map(Value::unspan)
            && *v < vars.count()
            && vars.label(*v).starts_with("___clos_")
        {
            out.insert(*v);
        }
    });
}

/// Collect the `OpDropFnRef(f)` nodes under an `if OpDistinctStore(OpFnRefClosure(f), …)`
/// guard on the same `f` — the emitter's stand-down release (`Run::standdown_drops`).  Every
/// node of a guarded arm is recorded under its own address and, where wrapped in a span, the
/// span's, as the walk that reads them meets either.
/// A keep temporary's drop (`__fkeep_N`, `closure_keep`) is not one: it ends an earlier record a
/// fn-ref kept, whose own release stood down, so its cascade is where that record's captures end
/// (`LOFT_RECORDS_NO_KEEP_DROP_CASCADE=1` counts it as a stand-down).
fn standdown_drops(
    data: &Data,
    vars: &crate::variables::Function,
    node: &Value,
    guarded: &mut Vec<u16>,
    out: &mut BTreeSet<usize>,
) {
    let (distinct, closure, drop) = (
        data.def_nr("OpDistinctStore"),
        data.def_nr("OpFnRefClosure"),
        data.def_nr("OpDropFnRef"),
    );
    let guard = |c: &Value| -> Option<u16> {
        if let Value::Call(op, a) = c.unspan()
            && *op == distinct
            && let Some(Value::Call(cl, b)) = a.first().map(Value::unspan)
            && *cl == closure
            && let Some(Value::Var(f)) = b.first().map(Value::unspan)
            && !(keep_drop_cascade() && *f < vars.count() && vars.label(*f).starts_with("__fkeep_"))
        {
            Some(*f)
        } else {
            None
        }
    };
    match node.unspan() {
        Value::If(c, t, e) => {
            standdown_drops(data, vars, c, guarded, out);
            if let Some(f) = guard(c) {
                guarded.push(f);
                standdown_drops(data, vars, t, guarded, out);
                guarded.pop();
            } else {
                standdown_drops(data, vars, t, guarded, out);
            }
            standdown_drops(data, vars, e, guarded, out);
        }
        Value::Call(op, a)
            if *op == drop
                && matches!(a.first().map(Value::unspan), Some(Value::Var(f)) if guarded.contains(f)) =>
        {
            out.insert(std::ptr::from_ref(node) as usize);
            out.insert(std::ptr::from_ref(node.unspan()) as usize);
        }
        _ => node.for_each_child(&mut |c| standdown_drops(data, vars, c, guarded, out)),
    }
}

fn closure_records(
    data: &Data,
    vars: &crate::variables::Function,
    body: &Value,
    fn_record: &mut BTreeMap<u16, u16>,
    leaving: &mut BTreeSet<u16>,
) {
    let child_rec = data.def_nr("OpChildRec");
    body.walk(&mut |n| {
        if let Value::Set(g, rhs) = n {
            if vars.label(*g).starts_with("___clos_")
                && matches!(rhs.unspan(), Value::Call(d, _) if *d == child_rec)
            {
                leaving.insert(*g);
            }
            if let Some(w) = built_record(data, rhs) {
                fn_record.insert(*g, w);
            }
        }
    });
}

/// The record of the closure `rhs` builds for the name it is bound to: the last one written in it.
/// `@FR-L-CapOwn` — one built as an argument that the call's answer captures (`a = wrap(fn() { i })`)
/// is not the name's: the name holds the closure `wrap` made over it, and calling it reads the
/// argument's record.  `LOFT_RECORDS_NO_ARGUMENT_BUILD=1` takes it as the name's.
fn built_record(data: &Data, rhs: &Value) -> Option<u16> {
    let rhs = rhs.unspan();
    if let Value::FnRef(_, w, _) = rhs
        && *w != u16::MAX
    {
        return Some(*w);
    }
    let captured = match rhs {
        Value::Call(d, _)
            if !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_ARGUMENT_BUILD").is_some()) =>
        {
            crate::capture_takeover::captured_params(data, *d)
        }
        _ => Vec::new(),
    };
    let mut found = None;
    let mut at = 0;
    rhs.for_each_child(&mut |c| {
        if !captured.contains(&at) {
            found = built_record(data, c).or(found);
        }
        at += 1;
    });
    found
}

fn is_analysed(data: &Data, d: u32) -> bool {
    let def = data.def(d);
    let def_body = data.body(d);
    matches!(def.def_type, DefType::Function)
        && !matches!(def_body.code.unspan(), Value::Null)
        && !def.name().starts_with("Op")
}

/// The analysed functions `d`'s body calls.
fn callees(data: &Data, d: u32) -> Vec<u32> {
    let mut out = BTreeSet::new();
    data.body(d).code.walk(&mut |v| {
        if let Value::Call(c, _) = v
            && is_analysed(data, *c)
        {
            out.insert(*c);
        }
    });
    out.into_iter().collect()
}

/// The strongly connected components of the call graph, callees before callers (Tarjan's
/// order), so each function is analysed after every function it calls outside its own cycle.
fn components(data: &Data, fns: &[u32]) -> Vec<Vec<u32>> {
    let edges: BTreeMap<u32, Vec<u32>> = fns.iter().map(|&d| (d, callees(data, d))).collect();
    let mut index: BTreeMap<u32, (usize, usize)> = BTreeMap::new();
    let mut on_stack: BTreeSet<u32> = BTreeSet::new();
    let mut stack: Vec<u32> = Vec::new();
    let mut out: Vec<Vec<u32>> = Vec::new();
    let mut next = 0usize;
    for &root in fns {
        if index.contains_key(&root) {
            continue;
        }
        // An explicit stack of (node, next edge to visit): a deep call chain must not
        // overflow the Rust stack.
        let mut work: Vec<(u32, usize)> = vec![(root, 0)];
        index.insert(root, (next, next));
        next += 1;
        stack.push(root);
        on_stack.insert(root);
        while let Some(&mut (v, ref mut i)) = work.last_mut() {
            let succ = &edges[&v];
            if *i < succ.len() {
                let w = succ[*i];
                *i += 1;
                if let Some(&(wi, _)) = index.get(&w) {
                    if on_stack.contains(&w) {
                        let e = index.get_mut(&v).expect("indexed");
                        e.1 = e.1.min(wi);
                    }
                } else {
                    index.insert(w, (next, next));
                    next += 1;
                    stack.push(w);
                    on_stack.insert(w);
                    work.push((w, 0));
                }
                continue;
            }
            work.pop();
            let (vi, vl) = index[&v];
            if let Some(&(p, _)) = work.last() {
                let pl = index[&p].1.min(vl);
                index.get_mut(&p).expect("indexed").1 = pl;
            }
            if vi == vl {
                let mut comp = Vec::new();
                while let Some(w) = stack.pop() {
                    on_stack.remove(&w);
                    comp.push(w);
                    if w == v {
                        break;
                    }
                }
                out.push(comp);
            }
        }
    }
    out
}

/// Every function's answer and its final run: the least fixpoint over the call graph, taken
/// component by component, callees first, so only a recursive component iterates.
/// `LOFT_RECORDS_SET_DBREF_VALUE_USE=1` — the value an `OpSetDbRef` writes into a slot counts as a
/// use of its store again.
fn set_dbref_value_use() -> bool {
    crate::env_once!(std::env::var_os("LOFT_RECORDS_SET_DBREF_VALUE_USE").is_some())
}

/// ` (line N)` after a finding seen at a source line; nothing before the first marker.
fn line_note(line: u32) -> String {
    if line == 0 {
        String::new()
    } else {
        format!(" (line {line})")
    }
}

/// A run's findings as report lines, and its shape output with the findings the heap graphs
/// veto moved into it (@PLN237 H2).
fn finding_lines(data: &Data, d: u32, run: &Run) -> (Vec<String>, ShapeOut) {
    let mut shape = shape_out(run);
    let mut lines: Vec<String> = Vec::new();
    let terms = (!run.findings.is_empty()).then(|| terms::Terms::of(data, d));
    for (f, line) in &run.findings {
        let detail = terms
            .as_ref()
            .map_or_else(|| f.detail.clone(), |t| t.say(&f.detail, *line));
        let text = format!(
            "store-{} {}{detail}{}",
            f.kind,
            site_label(run, f.site),
            line_note(*line)
        );
        // The heap graphs veto a store-lifetime finding about a local they
        // followed there with every target known (@PLN237 H2).
        let subject = f.detail.split('`').nth(1).unwrap_or_default();
        // @C180 — not a store a factory's closure shares: the graphs do not
        // follow a call's answer into the arguments it captured.
        let vetoed = if run.unvetoable(f) {
            false
        } else if f.kind == "leak" {
            run.shape.vetoes_leak(f.site)
        } else {
            run.shape.vetoes(f.kind, subject, *line)
                || run
                    .host_of_record(subject)
                    .is_some_and(|host| run.shape.vetoes(f.kind, &host, *line))
        };
        if f.kind == "leak"
            && run.shape.explain
            && let Some(why) = run.shape.leak_kept_by(f.site)
        {
            eprintln!("    leak of site {} kept: {why}", f.site);
        }
        if shapes::on() && vetoed {
            shape.vetoed.push(text);
        } else {
            lines.push(text);
        }
    }
    (lines, shape)
}

fn analyse_all(
    data: &Data,
    ops: &Ops,
    sum: &mut BTreeMap<u32, Summary>,
    holds: &mut BTreeSet<u32>,
    nulls: &mut BTreeSet<u32>,
    carries: &mut Carries,
) -> BTreeMap<u32, (Vec<String>, bool, ShapeOut)> {
    let fns: Vec<u32> = (0..data.definitions())
        .filter(|&d| is_analysed(data, d))
        .collect();
    for &d in &fns {
        sum.insert(d, Summary::Bottom);
    }
    let profile = std::env::var_os("LOFT_STORE_PROFILE").is_some();
    let t_all = std::time::Instant::now();
    let mut slow: Vec<(u128, u32)> = Vec::new();
    let mut runs = 0usize;
    let mut found: BTreeMap<u32, (Vec<String>, bool, ShapeOut)> = BTreeMap::new();
    for comp in components(data, &fns) {
        for _ in 0..8 {
            let mut changed = false;
            for &d in &comp {
                let t = std::time::Instant::now();
                if profile && std::env::var_os("LOFT_STORE_PROFILE_EACH").is_some() {
                    eprintln!("[stores] start {}", data.def(d).name());
                }
                let (answer, imprecise, lines, shape, run_carries, run_yields, run_links) = {
                    let run = run_fn(data, ops, sum, holds, nulls, carries, d);
                    let (lines, shape) = finding_lines(data, d, &run);
                    (
                        run.answer,
                        run.imprecise,
                        lines,
                        shape,
                        run.carries_out,
                        run.yields_out,
                        run.links_out,
                    )
                };
                runs += 1;
                if profile {
                    let us = t.elapsed().as_micros();
                    if us > 200_000 {
                        eprintln!(
                            "[stores] slow: {} took {} ms",
                            data.def(d).name(),
                            us / 1000
                        );
                    }
                    slow.push((us, d));
                }
                changed |= settle(sum, holds, nulls, d, answer, imprecise);
                changed |= carries.grow(d, run_carries, run_yields, run_links);
                found.insert(d, (lines, imprecise, shape));
            }
            if !changed {
                break;
            }
        }
    }
    if profile {
        slow.sort_unstable_by(|a, b| b.cmp(a));
        let top: Vec<String> = slow
            .iter()
            .take(8)
            .map(|(us, d)| format!("{}={}ms", data.def(*d).name(), us / 1000))
            .collect();
        eprintln!(
            "[stores] {} fns, {runs} runs, {} ms; slowest {}",
            fns.len(),
            t_all.elapsed().as_millis(),
            top.join(" ")
        );
    }
    found
}

/// Every finding of the records over the closed program, `(definition, line)`, in definition
/// order: what `LOFT_OWN_ORACLE=check-records` prints as `RED` lines, for the one-report
/// lifetime check (`crate::lifetime_check`).
pub fn findings(data: &Data) -> Vec<(u32, String)> {
    let ops = Ops::new(data);
    let mut sum = BTreeMap::new();
    let mut holds = BTreeSet::new();
    let mut nulls = BTreeSet::new();
    let mut carries = Carries::new();
    let found = analyse_all(data, &ops, &mut sum, &mut holds, &mut nulls, &mut carries);
    let mut out = Vec::new();
    for (d, (lines, imprecise, shape)) in &found {
        if !imprecise {
            out.extend(lines.iter().map(|l| (*d, l.clone())));
            // The graph set's findings where it followed the whole function, tagged (@PLN237 H1).
            if !shape.top {
                out.extend(shape.lines.iter().map(|l| {
                    // `store-<kind> <detail>`, the witness after it left out.
                    let first = l.lines().next().unwrap_or_default();
                    let (kind, detail) = first.split_once(' ').unwrap_or((first, ""));
                    (*d, format!("{kind} (heap graphs) {detail}"))
                }));
            }
        }
    }
    out
}

/// `@PLN237` — each analysed function's store facts, in the source's terms: per store where it
/// is made, the source locals and records that hold it, what it holds, where it ends and why,
/// and whether the function hands it out (`Run::story_lines`).  The lowering's temps never
/// appear.  A function the graphs gave up on says where; one the records lost says so.  For a
/// tool that keeps them beside a function's other state (the scoped image's `[state]` lines);
/// `LOFT_STORE_FACTS=<fn>` prints them under the checker as `STATE` lines.
pub fn store_facts(data: &Data) -> BTreeMap<u32, String> {
    shapes::set_facts(true);
    let found = {
        let ops = Ops::new(data);
        let mut sum = BTreeMap::new();
        analyse_all(
            data,
            &ops,
            &mut sum,
            &mut BTreeSet::new(),
            &mut BTreeSet::new(),
            &mut Carries::new(),
        )
    };
    shapes::set_facts(false);
    found
        .into_iter()
        .map(|(d, (_, imprecise, shape))| (d, facts_text(imprecise, &shape)))
        .collect()
}

/// The graph set's part of one function's walk (`analyse_all`): its findings with their
/// witness paths, the stores' facts where they are gathered, and how far it followed.
fn shape_out(run: &Run) -> ShapeOut {
    let terms = (!run.shape.findings.is_empty()).then(|| terms::Terms::of(run.data, run.d_nr));
    ShapeOut {
        lines: run
            .shape
            .findings
            .iter()
            .map(|(key, detail)| {
                let witness = run.shape.witness.get(key).map_or("", String::as_str);
                let detail = terms
                    .as_ref()
                    .map_or_else(|| detail.clone(), |t| t.say(detail, key.1));
                format!("store-{} {detail}{}{witness}", key.0, line_note(key.1))
            })
            .collect(),
        facts: if shapes::facts_on() {
            run.story_lines()
        } else {
            Vec::new()
        },
        top: run.shape.top,
        top_at: run.shape.top_at,
        max: run.shape.max,
        shadowed: run.shape.shadowed,
        vetoed: Vec::new(),
    }
}

/// One function's store facts as text (`store_facts`).
fn facts_text(imprecise: bool, shape: &ShapeOut) -> String {
    if shape.top {
        format!("stores=gave-up line={}", shape.top_at.map_or(0, |(l, _)| l))
    } else if imprecise {
        "stores=unknown".to_string()
    } else {
        shape.facts.join("\n")
    }
}

/// `LOFT_STORE_FACTS=<fn>`: the functions whose store facts the checker prints.
fn facts_shown(name: &str) -> bool {
    static ON: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    ON.get_or_init(|| std::env::var("LOFT_STORE_FACTS").ok())
        .as_deref()
        .is_some_and(|f| name.contains(f))
}

/// The observer entry point, at the end of `close_program`.
pub fn observe(data: &Data) {
    let table = std::env::var("LOFT_STORE_TABLE").ok();
    let check = std::env::var("LOFT_OWN_ORACLE").is_ok_and(|m| m == "check-records");
    if table.is_none() && !check {
        return;
    }
    let ops = Ops::new(data);
    let mut sum = BTreeMap::new();
    let mut holds = BTreeSet::new();
    let mut nulls = BTreeSet::new();
    let mut carries = Carries::new();
    let found = analyse_all(data, &ops, &mut sum, &mut holds, &mut nulls, &mut carries);
    let mut reds = 0usize;
    let (mut shape_reds, mut shape_top, mut shape_max, mut shadowed, mut vetoed) =
        (0usize, 0, 0, 0, 0);
    for d in (0..data.definitions()).filter(|&d| is_analysed(data, d)) {
        let name = data.def(d).name().to_string();
        let shown = table
            .as_deref()
            .is_some_and(|t| !t.is_empty() && name.contains(t));
        if !shown && !check {
            continue;
        }
        if shown {
            let run = run_fn(data, &ops, &sum, &holds, &nulls, &carries, d);
            print_records(&run, &name, sum[&d]);
        }
        if check && let Some((lines, false, _)) = found.get(&d) {
            for l in lines {
                eprintln!("RED {name}: {l}");
                reds += 1;
            }
        }
        if facts_shown(&name)
            && let Some((_, imprecise, shape)) = found.get(&d)
        {
            for l in facts_text(*imprecise, shape).lines() {
                eprintln!("STATE {name}: {l}");
            }
        }
        // The graph set's findings (`shapes.rs`), where it followed the whole function.
        if check && let Some((_, imprecise, shape)) = found.get(&d) {
            shape_max = shape_max.max(shape.max);
            shadowed += shape.shadowed;
            if !*imprecise {
                for l in &shape.vetoed {
                    eprintln!("VETO {name}: {l}");
                    vetoed += 1;
                }
            }
            if shape.top || *imprecise {
                shape_top += usize::from(shape.top);
                if let Some((line, shadow)) = shape.top_at {
                    eprintln!(
                        "SHAPE {name}: gave up at line {line}{}: more graphs than the cap",
                        if shadow {
                            " (in an arm the records rule out)"
                        } else {
                            ""
                        }
                    );
                }
            } else {
                for l in &shape.lines {
                    eprintln!("SHAPE {name}: {l}");
                    shape_reds += 1;
                }
            }
        }
    }
    if check {
        eprintln!("STORE-RECORDS: {reds} RED finding(s)");
        if shapes::on() {
            eprintln!(
                "STORE-SHAPES: {shape_reds} finding(s); gave up in {shape_top} function(s); \
                 at most {shape_max} graph(s); {shadowed} arm(s) the records rule out and a graph runs; \
                 {vetoed} records finding(s) vetoed"
            );
        }
    }
}

fn site_label(run: &Run, site: u32) -> String {
    let Some(rec) = run.sites.get(site as usize) else {
        return String::new();
    };
    if !terms::raw() {
        // In the source's terms (@PLN237 H5): what made the store, and where.
        let at = if rec.line == 0 {
            String::new()
        } else {
            format!(" at line {}", rec.line)
        };
        return match rec.origin.as_ref() {
            Some(Origin::Mint | Origin::MintInto(_)) => format!("[the store made{at}] "),
            Some(Origin::Copy) => format!("[a copy made{at}] "),
            Some(Origin::Place) => format!("[the record placed{at}] "),
            Some(Origin::Call(d)) => {
                let f = run.data.def(*d).name();
                let f = f.strip_prefix("n_").unwrap_or(f);
                format!("[the store `{f}(…)` answers{at}] ")
            }
            Some(Origin::Held(d)) => {
                let f = run.data.def(*d).name();
                let f = f.strip_prefix("n_").unwrap_or(f);
                format!("[a store the answer of `{f}(…)` holds{at}] ")
            }
            Some(Origin::ValueCall(g)) => {
                format!(
                    "[the store a call through `{}` answers{at}] ",
                    run.var_name(*g)
                )
            }
            None => String::new(),
        };
    }
    match rec.origin.as_ref() {
        Some(Origin::Mint | Origin::MintInto(_)) => format!("[store #{site}, minted] "),
        Some(Origin::Copy) => format!("[store #{site}, copied] "),
        Some(Origin::Place) => format!("[store #{site}, placed] "),
        Some(Origin::Call(d)) => {
            format!("[store #{site}, answered by {}] ", run.data.def(*d).name())
        }
        Some(Origin::Held(d)) => {
            format!(
                "[store #{site}, held by the answer of {}] ",
                run.data.def(*d).name()
            )
        }
        Some(Origin::ValueCall(g)) => {
            format!("[store #{site}, answered through {}] ", run.var_name(*g))
        }
        None => String::new(),
    }
}

fn print_records(run: &Run, name: &str, sum: Summary) {
    eprintln!(
        "[stores] fn {name}: answers {sum:?}{}{}",
        if run.answer.holds {
            ", holding a store it made"
        } else {
            ""
        },
        if run.imprecise {
            " (imprecise: no findings)"
        } else {
            ""
        }
    );
    for (i, s) in run.sites.iter().enumerate() {
        let holders: Vec<String> = s.holders.iter().map(|v| run.var_name(*v)).collect();
        eprintln!(
            "[stores]   #{i} {} holders=[{}] uses=[{}] ends=[{}]",
            site_label(run, i as u32).trim_end(),
            holders.join(", "),
            s.uses.iter().cloned().collect::<Vec<_>>().join(", "),
            s.ends.iter().cloned().collect::<Vec<_>>().join(", "),
        );
    }
    for (f, line) in &run.findings {
        eprintln!(
            "[stores]   {} {}{}{}",
            f.kind,
            site_label(run, f.site),
            f.detail,
            line_note(*line)
        );
    }
}

/// A copy of a fn PARAMETER (`q = p`): it names the closure record the caller built, as `p`
/// does, so a yield of `q` hands it over (`Carries::yields`, loft#2909).  Only the copy
/// itself: a value merely answering what a parameter names (an advance of a generator handed
/// one) binds nothing.  `LOFT_RECORDS_NO_FN_PARAM_COPY=1` binds it to nothing.
fn fn_param_copy(function: &crate::variables::Function, val: &Value, value: &Val) -> bool {
    matches!(val.unspan(), Value::Var(p) if function.is_argument(*p))
        && value.pts.iter().any(|p| matches!(p, Pt::Param(_)))
        && !crate::env_once!(std::env::var_os("LOFT_RECORDS_NO_FN_PARAM_COPY").is_some())
}

/// Does `v` end — through its blocks' tails and both arms of every `if` — in tuple literals
/// and tuple locals only, with at least one branch or a block inside a block on the way?
/// (`x = { k = 1; v[k]! }`: `assign_bound` opens one block itself.)
fn branch_ends_in_tuples(data: &Data, function: &crate::variables::Function, v: &Value) -> bool {
    fn tails(
        data: &Data,
        function: &crate::variables::Function,
        v: &Value,
        branched: bool,
    ) -> Option<bool> {
        match v.unspan() {
            Value::If(_, a, b) => {
                Some(tails(data, function, a, true)? && tails(data, function, b, true)?)
            }
            Value::Block(bl) => {
                let at = value_statement(data, &bl.operators)?;
                let tail = &bl.operators[at];
                let deeper = matches!(tail.unspan(), Value::Block(_));
                tails(data, function, tail, branched || deeper)
            }
            Value::Tuple(_) => Some(branched),
            Value::Var(t) if is_tuple_local(function, *t) => Some(branched),
            _ => None,
        }
    }
    tails(data, function, v, false).unwrap_or(false)
}

/// Is `t` a tuple this frame holds, with members the records follow by name?
fn is_tuple_local(function: &crate::variables::Function, t: u16) -> bool {
    t < function.count()
        && !function.is_argument(t)
        && matches!(function.tp(t).base(), crate::data::Type::Tuple(_))
}

/// The statement a list of them answers with: the last that is no release, for the scope pass
/// puts a scope's releases after its tail (`{ …; (a, b); OpFreeRef(__disp_1) }`).
fn value_statement(data: &Data, ops: &[Value]) -> Option<usize> {
    ops.iter().rposition(|op| {
        !(crate::op_sets::is_release_statement(data, op)
            || crate::op_sets::is_release_guard(data, op))
    })
}

/// Does a vector or keyed local's first null init mint a store (`bind_lowering`'s answer)?
fn null_init_mints(
    arm: crate::bind_lowering::FirstArm,
    function: &crate::variables::Function,
    x: u16,
) -> bool {
    match arm {
        crate::bind_lowering::FirstArm::VectorNull => {
            crate::bind_lowering::vector_null_mints(function, x)
        }
        crate::bind_lowering::FirstArm::KeyedNull => {
            crate::bind_lowering::keyed_null_mints(function, x)
        }
        _ => false,
    }
}

/// The records driven from a hand-built function body: a shape no source spelling reaches
/// (no loft source frees) can still be checked to be reported, and each rule gets a unit test.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::data::{Type, v_block, v_if};

    /// A callee whose arms build into its buffer and answer a parameter returns three things:
    /// the store it mints into a null buffer, the buffer handed back, and the parameter.  The
    /// answer is `BufArg` in every order they are met in; read as `Unknown` in one of them,
    /// the store a caller's discarded answer leaked went unreported (`@FR-H-Free`).
    #[test]
    fn a_buffer_its_parameter_and_its_mint_join_in_any_order() {
        use Summary::{Arg, Buf, BufArg};
        let parts = [Buf(2), Arg(0), Arg(2)];
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let got = order
                .iter()
                .fold(Summary::Bottom, |acc, &i| acc.join(parts[i]));
            assert_eq!(got, BufArg(2, 0), "order {order:?}");
        }
        // A third argument is not the buffer or the parameter: not followed.
        assert_eq!(BufArg(2, 0).join(Arg(1)), Summary::Unknown);
        assert_eq!(Buf(2).join(Summary::Args(0b011)), Summary::Unknown);
    }

    /// A callee answering a stored reference's referent on one path and a fresh store on the
    /// other answers `JoinSlot` (loft#2511), whichever order the returns are met in; the same
    /// slot of another argument, or a plain argument beside it, is not followed.
    #[test]
    fn a_referent_beside_a_fresh_store_is_a_slot_join() {
        use Summary::{Arg, Fresh, JoinSlot, Slot, Unknown};
        assert_eq!(Fresh.join(Slot(0, 0)), JoinSlot(0, 0));
        assert_eq!(Slot(0, 0).join(Fresh), JoinSlot(0, 0));
        assert_eq!(JoinSlot(0, 0).join(Slot(0, 0)), JoinSlot(0, 0));
        assert_eq!(Slot(0, 0).join(Slot(0, 0)), Slot(0, 0));
        assert_eq!(JoinSlot(0, 0).join(Slot(1, 0)), Unknown);
        assert_eq!(Slot(0, 0).join(Arg(0)), Unknown);
    }

    /// Parse `source` beside the stdlib, run the scope pass, replace `fn_name`'s body by what
    /// `body` builds from (the data, the function's number), and answer the records' findings
    /// for it.
    fn findings(
        source: &str,
        fn_name: &str,
        body: impl FnOnce(&Data, u32) -> Value,
    ) -> Vec<String> {
        let mut p = crate::parser::Parser::new();
        p.parse_stdlib(concat!(env!("CARGO_MANIFEST_DIR"), "/default"))
            .expect("read the stdlib");
        p.parse_str(source, "<records-test>", false);
        crate::scopes::check(&mut p.data, &mut p.database);
        let d = p.data.def_nr(fn_name);
        assert_ne!(d, u32::MAX, "no function {fn_name}");
        let code = body(&p.data, d);
        p.data.bodies[d as usize].code = code;
        let ops = Ops::new(&p.data);
        let mut sum = BTreeMap::new();
        analyse_all(
            &p.data,
            &ops,
            &mut sum,
            &mut BTreeSet::new(),
            &mut BTreeSet::new(),
            &mut Carries::new(),
        )
        .remove(&d)
        .map(|(lines, _, _)| lines)
        .unwrap_or_default()
    }

    fn call(data: &Data, op: &str, args: Vec<Value>) -> Value {
        let d = data.def_nr(op);
        assert_ne!(d, u32::MAX, "no op {op}");
        Value::Call(d, args)
    }

    /// A plain free of a variable that names the caller's store on one path and its own on the
    /// other releases the caller's store on the first (`@FR-F-ParamHeap`): `x` is bound to
    /// parameter `p` where `c` holds and minted where it does not, then freed.  Falsified by
    /// `LOFT_RECORDS_NO_MAYBE_PARAM_END` (the finding goes away), and by binding `x` only
    /// to its own store (no `Param` point to report).
    #[test]
    fn a_free_of_a_maybe_parameter_store_is_a_wrong_end() {
        let src = "struct S2 { a: integer }\n\
                   fn t(p: S2, c: boolean) { x = S2 { a: 1 }; }\n\
                   fn main() { t(S2 { a: 2 }, true); }\n";
        let found = findings(src, "n_t", |data, d| {
            let vars = &data.body(d).variables;
            let var = |name: &str| Value::Var(vars.var(crate::variables::VarName::written(name)));
            let tp = Value::Int(i32::from(data.def(data.def_nr("S2")).known_type()));
            v_block(
                vec![
                    v_if(
                        var("c"),
                        call(data, "OpPutRef", vec![var("x"), var("p")]),
                        call(data, "OpDatabase", vec![var("x"), tp]),
                    ),
                    call(data, "OpFreeRef", vec![var("x")]),
                ],
                Type::Void,
                "records-test",
            )
        });
        assert!(
            found
                .iter()
                .any(|l| l.contains("wrong-end") && l.contains("may be the caller's store")),
            "a plain free of `x`, the caller's store on one path, must read as a wrong end; the \
             records said:\n{}",
            found.join("\n")
        );
    }

    /// A keyed work ref viewing a field of a local record is made again in place: the re-mint
    /// clears the whole store (a keyed type has no place mint), so the record holding the field
    /// ends, and a read of it after is a use after its end (`@FR-O-Detach`, P4-D19: the generic keyed
    /// field write seeded its buffer from the field).  Falsified by
    /// `LOFT_RECORDS_NO_KEYED_REMINT_ENDS` (the re-mint ends nothing but the view).
    #[test]
    fn a_keyed_remint_through_a_field_view_ends_the_record_holding_it() {
        let src = "struct Itm { k: text }\n\
                   struct Bag { m: hash<Itm[k]>, n: integer }\n\
                   fn look(b: Bag) -> integer { b.n }\n\
                   fn remint_q() { q = Bag { n: 1 }; h: hash<Itm[k]> = q.m; }\n\
                   fn main() { remint_q(); look(Bag { n: 2 }); }\n";
        let found = findings(src, "n_remint_q", |data, d| {
            let vars = &data.body(d).variables;
            let var = |name: &str| Value::Var(vars.var(crate::variables::VarName::written(name)));
            let bag = Value::Int(i32::from(data.def(data.def_nr("Bag")).known_type()));
            v_block(
                vec![
                    call(data, "OpDatabase", vec![var("q"), bag.clone()]),
                    crate::data::v_set(
                        vars.var(crate::variables::VarName::written("h")),
                        call(
                            data,
                            "OpGetField",
                            vec![var("q"), Value::Int(8), bag.clone()],
                        ),
                    ),
                    call(data, "OpDatabase", vec![var("h"), bag.clone()]),
                    call(data, "n_look", vec![var("q")]),
                ],
                Type::Void,
                "records-test",
            )
        });
        assert!(
            found
                .iter()
                .any(|l| l.contains("use-after-end") && l.contains("`q`")),
            "the read of `q`, whose store the keyed re-mint of `h` cleared, must read as a \
             use after its end; the records said:\n{}",
            found.join("\n")
        );
    }

    /// The same re-mint through a view of a `&` parameter's keyed field clears the CALLER's
    /// store: a wrong end (`@FR-O-Detach`, P4-D19).  Falsified by
    /// `LOFT_RECORDS_NO_KEYED_REMINT_ENDS`.
    #[test]
    fn a_keyed_remint_through_a_parameter_field_view_is_a_wrong_end() {
        let src = "struct Itm { k: text }\n\
                   struct Bag { m: hash<Itm[k]>, n: integer }\n\
                   fn remint_b(b: &Bag) { h: hash<Itm[k]> = b.m; b.n = 2; }\n\
                   fn main() { b = Bag { m: [], n: 1 }; remint_b(b); }\n";
        let found = findings(src, "n_remint_b", |data, d| {
            let vars = &data.body(d).variables;
            let var = |name: &str| Value::Var(vars.var(crate::variables::VarName::written(name)));
            let bag = Value::Int(i32::from(data.def(data.def_nr("Bag")).known_type()));
            v_block(
                vec![
                    crate::data::v_set(
                        vars.var(crate::variables::VarName::written("h")),
                        call(
                            data,
                            "OpGetField",
                            vec![var("b"), Value::Int(8), bag.clone()],
                        ),
                    ),
                    call(data, "OpDatabase", vec![var("h"), bag]),
                ],
                Type::Void,
                "records-test",
            )
        });
        assert!(
            found
                .iter()
                .any(|l| l.contains("wrong-end") && l.contains("clears the caller's store `b`")),
            "the keyed re-mint of `h`, a view of `b`'s field, must read as a wrong end; the \
             records said:\n{}",
            found.join("\n")
        );
    }

    /// `design-stale-names.md` F6: an alias made AFTER a store's end is in `stale`, so a free
    /// through it is still a re-free.  `h` mints the store and `w` names it on one arm only
    /// (`{null, store}` after the join); the free through `h` ends it on every path; then `k` is
    /// bound from `w` — a MAY alias made after the end, so not in the must-set `ended` — and
    /// freed.  Where the arm ran, `k` names the freed store: the finding must stand.  Falsified
    /// by dropping the alias insertion in `bind`: `k` is then in neither set and the re-free is
    /// silenced as a name that never named the freed store.
    #[test]
    fn an_alias_made_after_the_end_still_reads_as_a_second_free() {
        let src = "struct S1 { a: integer }\n\
                   fn t(c: boolean) { h = S1 { a: 1 }; w = S1 { a: 2 }; k = S1 { a: 3 }; }\n\
                   fn main() { t(true); }\n";
        let found = findings(src, "n_t", |data, d| {
            let vars = &data.body(d).variables;
            let var = |name: &str| Value::Var(vars.var(crate::variables::VarName::written(name)));
            let tp = Value::Int(i32::from(data.def(data.def_nr("S1")).known_type()));
            v_block(
                vec![
                    call(data, "OpDatabase", vec![var("h"), tp]),
                    v_if(
                        var("c"),
                        call(data, "OpPutRef", vec![var("w"), var("h")]),
                        Value::Null,
                    ),
                    call(data, "OpFreeRef", vec![var("h")]),
                    call(data, "OpPutRef", vec![var("k"), var("w")]),
                    call(data, "OpFreeRef", vec![var("k")]),
                ],
                Type::Void,
                "records-test",
            )
        });
        assert!(
            found
                .iter()
                .any(|l| l.contains("re-free") && l.contains("`k`")),
            "the free through `k`, bound from a stale name after the end, must read as a second \
             free; the records said:\n{}",
            found.join("\n")
        );
    }
}
