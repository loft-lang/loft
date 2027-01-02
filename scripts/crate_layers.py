#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The module graph of the `loft` library crate, and the layers it is split into (@PLN191).

A crate can only depend on crates below it, so a split of `src/` into crates needs every
reference between top-level modules to point DOWN the layering.  This script reads the
references from the tree — `crate::m`, `use crate::{m, …}`, `super::m` from a top-level file,
the exported macros by name — and answers:

  graph [MOD]     every module's outgoing edges with counts (or one module's in + out)
  scc             the strongly connected components with more than one module: a cycle
                  cannot be split across crates, so each is cut or kept in one crate
  check [-v]      every module assigned to exactly one layer in LAYERS below, and every
                  BACK-EDGE (a reference from a lower layer to a higher one, or between two
                  SIBLINGS layers in either direction) by file:line;
                  exit 1 when a module is unassigned or a back-edge count exceeds BUDGET
  sites A B       every reference from module A to module B, by file:line
  selftest        the back-edge rule on a made-up layering (upward, downward, sibling)
  runtime [-v]    the references out of the RUNTIME set, by module pair (every site with -v);
                  `check` holds their count to RUNTIME_BUDGET
  runtime-add MOD / runtime-drop MOD
                  put MOD in / take MOD out of RUNTIME (rewrites the list here, sorted); then
                  `lower`, which refuses when the count out of the set rose
  move MOD LAYER  put module MOD in LAYER (rewrites LAYERS in this file, sorted)
  lower [--relayer]
                  set every budget the tree has fallen below to the tree's count; it never
                  raises one — an upward reference is cut, not budgeted.  `--relayer` is
                  for a `move` that shifts references between pairs: it may raise a pair
                  only when the TOTAL falls, and names each pair it raised

Only the library is read: `src/main.rs`, `src/bin/` and `src/gendoc.rs` are binaries, which
sit above every layer.  Comments are skipped; code in `#[cfg(test)]` blocks is counted,
because a test in a lower crate that names a higher one has to move too.
"""

from __future__ import annotations

import bisect
import re
import sys
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SRC = ROOT / "src"

# The layers, bottom up (@C153: placed by who can use the code).  A module may reference its own
# layer and any layer below, except a
# layer SIBLINGS names beside it.  core: the IR types, keys, stores, database, and the runtime
# compiled programs call (@PLN191's RUNTIME set); front: lexer-to-IR; opt: what every backend
# asks and the IR-phase rewrites; interp: the bytecode compiler and the interpreter; lower: a
# compiled target's decisions as data; rust: src/fill.rs's generator (`create`); facade:
# the tools (@PLN200).  Every other module sits where the fewest references cross a layer
# upward.  A new module is added to the layer it belongs in.  `lib` is lib.rs's own items —
# its macros and host imports, which every layer uses.
LAYERS: list[tuple[str, list[str]]] = [
    ("core", [
        "api_diff", "api_surface", "arena", "base64", "bound_append", "btree", "build_phase",
        "byte_copy", "c_libs", "c_shim", "c_signature", "cache", "cache_gc", "calc", "const_off",
        "call_frames", "call_graph", "cargo_layout", "compact", "components", "const_eval",
        "coroutine_host", "coroutine_layout", "crash_report", "cs_census", "data", "data_ref",
        "data_store", "database", "debug_token", "develop", "diagnostic_render", "diagnostics",
        "doc_catalogue", "doc_construct", "doc_render", "documentation", "engine_host",
        "exit_code", "exit_record", "exit_vector", "fault_log", "ffi_deliver", "file_access",
        "fixpoint", "fnref", "forward_result", "frame_calls", "fs_ops", "fxhash", "git_query",
        "hash", "host_abi", "host_imports", "host_print", "html_embed", "html_fonts", "install",
        "integrity", "ir_schema", "ir_schema_gen", "ir_shape", "json", "keys", "layout_schema", "library_origin",
        "ledger", "lexer", "lib", "lib_ids", "libscan", "limits", "literal_append",
        "live_control", "live_rebuild", "lockfile", "log_config", "logger", "loop_kernels",
        "loop_shape", "manifest", "manifest_names", "migrate_long", "mmap_file", "narrow", "native", "native_bind",
        "native_build", "net", "net_profile", "null_census", "null_exit", "op_census", "op_layout", "op_sets",
        "ops", "package", "package_layout", "page_metrics", "paged_reader", "par_pool",
        "per_file", "placement", "platform", "platform_census", "png_store", "process_run",
        "radix_db", "radix_tree", "registry", "registry_advisories",
        "registry_cache", "registry_index", "registry_keys", "registry_signing", "repeat_run",
        "repl_doc", "resolution", "resolution_inputs", "resolution_scope", "return_field", "rewrite_census", "rows",
        "runtime_error", "rust_spelling", "sandbox", "sandbox_library", "schema_sidecar", "self_update",
        "ship_tier", "siphash", "slice_text", "slot_alias", "source_name", "source_scan",
        "spatial", "stack_census", "stack_verify", "stdlib_ops", "stdlib_sources", "store",
        "store_budget", "store_census", "store_guard", "store_trace", "take_local", "text_calls",
        "text_null", "text_run", "timeout", "tls", "trace", "trie_db", "triggers", "tuple_links", "upgrade_names",
        "twins", "type_schema", "variables", "vec_copy", "vector", "verify_self", "vp_census",
        "walks", "wasm", "wasm_assets", "web_browser", "web_bytes", "wrapper_inline",
        "ws_handshake",
    ]),
    ("front", [
        "bind_lowering", "capture_takeover", "complete_writes", "const_fn", "const_literal", "copy_manifest",
        "copy_view", "ctor_shape", "cursor_plain", "discharge_into", "effect_confined", "empty_slot",
        "enum_place", "forward_walk", "gen_facts", "gen_inline", "headers", "host_result", "host_store",
        "in_range", "ir_node", "ir_read", "ir_store", "leaf_shape", "lease", "lent_answer", "lent_parts", "lifetime_check",
        "literal_host", "live_buffer", "loop_kernel_rewrite", "ownership_cfg", "par_facts",
        "parser", "place_result", "program_asks", "program_fills", "program_layouts", "pure_reuse", "rebind_place", "same_read", "scope_check", "scopes",
        "shared_call",
        "single_use", "slice_into", "spent", "store_records", "tail_frame", "tells_copy", "typedef",
        "unseen_code", "use_analysis", "lost_parameter", "variants", "answer_copies", "closure_copy", "closure_depth", "closure_frame",
    ]),
    ("opt", [
        "ctor_literal", "exp_pow", "leaf_inline", "native_gate", "opt", "self_replace",
        "text_len", "value_record", "zero_count",
    ]),
    ("interp", [
        "c_call", "compile", "debugger", "extensions", "fill", "fuzz_keyed", "fuzz_oracle",
        "interp", "introspect", "live_dispatch", "live_reload", "native_adopt", "parallel",
        "parallel_natives", "profiler", "stack", "state", "wasm_gl",
    ]),
    ("lower", [
        "lower",
    ]),
    ("rust", [
        "create",
    ]),
    ("c", [
        "c",
    ]),
    ("facade", [
        "compiled_stdlib", "doc_site", "fix_apply", "host", "lib_placement", "lsp",
        "native_artifact", "repl", "rpc", "script", "serve", "startup_cache", "wasm_debug",
        "wasm_entry", "wasm_threads",
    ]),
]

# Layer pairs that may not name each other in EITHER direction (@PLN200): the interpreter and
# the compiled targets' layers are siblings above `opt`, so a reference from one to the other is
# forbidden like an upward one, whichever way it points in the list order, and is budgeted in
# BUDGET the same way.
SIBLINGS: list[tuple[str, str]] = [
    ("interp", "lower"),
    ("interp", "rust"),
    ("interp", "c"),
    ("rust", "c"),
]

# Back-edges allowed per (from-layer, to-layer) while @PLN200's B1 and B2 cut them: a ratchet.
# A count may only fall; `check` fails when one rises, and when one has fallen below its
# budget without the budget being lowered, so the number here is always the tree's.
BUDGET: dict[tuple[str, str], int] = {
}

# The RUNTIME (@PLN191 R1): the modules a compiled program linked — what the retired Rust
# writer named (`loft::store`, …) and what those reach — which become ONE crate,
# `loft-runtime`, that the `loft` binary uses as a single dependency.  Kept whole so the
# optimiser sees all of it at once: compiled-code speed is the first priority.  Seeded from
# the closure of the generated code's roots with the compiler, the interpreter (`State`), the
# live tier and the IR/tooling ring left out.  A runtime module may name only runtime modules
# (and `lib`'s macros); every reference out of the set is counted against RUNTIME_BUDGET, a
# ratchet that only falls.  A module leaves the set only when nothing in the set names it.
RUNTIME: list[str] = [
    "arena", "base64", "btree", "c_libs", "cache", "calc", "call_frames", "cargo_layout",
    "const_off", "coroutine_host", "crash_report", "database", "debug_token", "diagnostic_render",
    "diagnostics", "engine_host", "exit_code", "fault_log", "file_access", "fxhash", "git_query",
    "hash", "host_abi", "host_print", "integrity", "json", "keys", "ledger", "lexer", "limits",
    "live_control", "live_rebuild", "lockfile", "log_config", "logger", "loop_kernels",
    "mmap_file", "narrow", "native", "native_bind", "net", "net_profile", "op_census", "ops",
    "page_metrics", "paged_reader", "par_pool", "per_file", "placement", "platform", "png_store",
    "process_run", "radix_db", "radix_tree", "resolution_scope", "rewrite_census",
    "runtime_error", "schema_sidecar", "siphash", "source_name", "stack_verify", "store",
    "store_budget", "store_census", "store_guard", "store_trace", "text_null", "timeout", "tls",
    "trie_db", "vector", "walks", "wasm", "wasm_assets", "web_browser", "web_bytes",
    "ws_handshake",
]

# References from a RUNTIME module to a module outside it, while R2 of @PLN191 cuts them.
RUNTIME_BUDGET: int = 0

# The interpreter's ENTRY (@PLN200 B2.6): outside the `interp` layer, code reaches an
# interpreter module only through `interp` (src/interp.rs), the one place its surface is
# stated.  Counted over the library's modules and over the driver binaries, which name the
# library as `loft::` (src/main.rs and its modules, src/bin/).  A ratchet like the others.
ENTRY_MODULE: str = "interp"
ENTRY_BUDGET: int = 0
DRIVER_FILES: list[str] = ["main.rs", "native_utils.rs", "test_runner.rs", "android.rs", "bin"]
LOFT_PATH = re.compile(r"loft::([A-Za-z_0-9]+)")

BIN_FILES = {"main.rs", "gendoc.rs"}


def lib_modules() -> dict[str, Path]:
    """Top-level modules declared in lib.rs, mapped to their file or directory."""
    text = (SRC / "lib.rs").read_text(encoding="utf-8")
    mods = {}
    for m in re.finditer(r"^\s*(?:pub(?:\([a-z]+\))?\s+)?mod\s+([a-z_0-9]+)\s*;", text, re.M):
        name = m.group(1)
        if (SRC / f"{name}.rs").exists():
            mods[name] = SRC / f"{name}.rs"
        elif (SRC / name / "mod.rs").exists():
            mods[name] = SRC / name
    return mods


def module_files(mods: dict[str, Path]) -> list[tuple[str, Path, bool]]:
    """(top-level module, file, is_top_file) for every library source file.

    `is_top_file` is true for a file whose `super` is the crate root: `src/x.rs` and
    `src/x/mod.rs`.  A `#[path]`-included file is attributed to the directory it sits in."""
    out = []
    for name, p in mods.items():
        if p.is_file():
            out.append((name, p, True))
            sub = SRC / name
            if sub.is_dir():
                for f in sorted(sub.rglob("*.rs")):
                    out.append((name, f, False))
        else:
            for f in sorted(p.rglob("*.rs")):
                out.append((name, f, f.name == "mod.rs" and f.parent == p))
    out.append(("lib", SRC / "lib.rs", True))
    return out


# Comments, string literals and char literals, matched left to right so a `//` inside a
# string is no comment and a quote inside a comment is no string.  The native generator
# holds Rust it EMITS as strings (`"crate::state::…"`); those are not references.
_NOISE = re.compile(
    r'/(?:/[^\n]*|\*.*?\*/)'      # a line or block comment
    r'|"(?:\\.|[^"\\])*"'          # a string (a `b"…"` byte string from its quote)
    r"|'(?:\\.|[^'\\])'"           # a char literal; a lifetime never closes, so never matches
    r'|r(#*)".*?"\1',                # a raw string, `r#"…"#`
    re.S,
)


def _blank(m: re.Match) -> str:
    s = m.group(0)
    if "\n" not in s:
        return " " * len(s)
    return "\n".join(" " * len(x) for x in s.split("\n"))


def blank_noise(text: str) -> str:
    """The text with every comment and literal blanked, newlines kept, so offsets and line
    numbers are the source's."""
    return _NOISE.sub(_blank, text)


def macro_homes(mods: dict[str, Path]) -> dict[str, str]:
    """`#[macro_export]` macro name -> the module defining it."""
    homes = {}
    for name, p, _top in module_files(mods):
        text = p.read_text(encoding="utf-8")
        for m in re.finditer(r"#\[macro_export\]\s*(?:#\[[^\]]*\]\s*)*macro_rules!\s*([a-z_0-9]+)", text):
            homes[m.group(1)] = name
    return homes


def lib_reexports() -> dict[str, str]:
    """`pub use m::item;` in lib.rs: item -> m, so `crate::item` resolves to m."""
    out = {}
    for m in re.finditer(r"^\s*pub\s+use\s+([a-z_0-9]+)::(?:[a-z_0-9]+::)*([A-Za-z_0-9]+)\s*;",
                         (SRC / "lib.rs").read_text(encoding="utf-8"), re.M):
        out[m.group(2)] = m.group(1)
    return out


USE_GROUP = re.compile(r"use\s+(?:crate|super)::\{")
CRATE_PATH = re.compile(r"crate::([A-Za-z_0-9]+)")
SUPER_PATH = re.compile(r"super::([A-Za-z_0-9]+)")


def group_heads(text: str, start: int) -> tuple[list[str], int]:
    """The depth-1 path heads of a `use crate::{ … }` group starting at `{`."""
    depth = 0
    heads = []
    token = ""
    expecting = True
    i = start
    while i < len(text):
        c = text[i]
        if c == "{":
            depth += 1
            if depth == 1:
                expecting = True
        elif c == "}":
            depth -= 1
            if depth == 0:
                return heads, i
        elif depth == 1 and c == ",":
            expecting = True
        elif depth == 1 and expecting and (c.isalnum() or c == "_"):
            token += c
            if not (text[i + 1].isalnum() or text[i + 1] == "_"):
                heads.append(token)
                token = ""
                expecting = False
        i += 1
    return heads, i


def references(mods: dict[str, Path]):
    """Yield (from_module, to_module, file, line_no) for every cross-module reference."""
    names = set(mods)
    macros = macro_homes(mods)
    reexp = lib_reexports()

    def resolve(head: str) -> str | None:
        if head in names:
            return head
        if head in reexp:
            return reexp[head]
        if head in macros:
            return macros[head]
        if head in ("self", "super", "crate"):
            return None
        return "lib"

    for owner, path, top in module_files(mods):
        text = blank_noise(path.read_text(encoding="utf-8"))
        starts = [0] + [m.end() for m in re.finditer("\n", text)]

        def line_of(pos: int) -> int:
            return bisect.bisect_right(starts, pos)

        def bare(pos: int) -> bool:
            """No identifier character (or `::`) right before `pos`: a path that STARTS here."""
            return pos == 0 or not (text[pos - 1].isalnum() or text[pos - 1] in "_:")

        # Every search below starts on a literal, so the regex engine skips ahead with a fast
        # substring search instead of trying a pattern at every character.
        for m in USE_GROUP.finditer(text):
            if not bare(m.start()) or ("super" in m.group(0) and not top):
                continue
            heads, _end = group_heads(text, m.end() - 1)
            for h in heads:
                tgt = resolve(h)
                if tgt and tgt != owner:
                    yield owner, tgt, path, line_of(m.start())
        for m in CRATE_PATH.finditer(text):
            if not (bare(m.start()) or text[m.start() - 1] == "$"):
                continue
            tgt = resolve(m.group(1))
            if tgt and tgt != owner:
                yield owner, tgt, path, line_of(m.start())
        if top:
            for m in SUPER_PATH.finditer(text):
                if not bare(m.start()):
                    continue
                tgt = resolve(m.group(1))
                if tgt and tgt != owner:
                    yield owner, tgt, path, line_of(m.start())
        if macros:
            pos = text.find("!")
            while pos >= 0:
                start = pos
                while start > 0 and (text[start - 1].isalnum() or text[start - 1] == "_"):
                    start -= 1
                name = text[start:pos]
                # `crate::name!` is counted with the paths above
                if name in macros and not text[max(0, start - 2):start] == "::":
                    tgt = macros[name]
                    if tgt != owner:
                        yield owner, tgt, path, line_of(start)
                pos = text.find("!", pos + 1)


def edge_counts(mods):
    edges = defaultdict(lambda: defaultdict(int))
    for a, b, _p, _l in references(mods):
        edges[a][b] += 1
    return edges


def sccs(nodes, edges):
    """Tarjan's algorithm; returns the components, each a sorted list."""
    index = {}
    low = {}
    stack = []
    on = set()
    out = []
    counter = [0]
    sys.setrecursionlimit(10000)

    def visit(v):
        index[v] = low[v] = counter[0]
        counter[0] += 1
        stack.append(v)
        on.add(v)
        for w in edges.get(v, {}):
            if w not in index:
                visit(w)
                low[v] = min(low[v], low[w])
            elif w in on:
                low[v] = min(low[v], index[w])
        if low[v] == index[v]:
            comp = []
            while True:
                w = stack.pop()
                on.discard(w)
                comp.append(w)
                if w == v:
                    break
            out.append(sorted(comp))

    for v in sorted(nodes):
        if v not in index:
            visit(v)
    return out


def layer_of() -> dict[str, tuple[int, str]]:
    out = {}
    for i, (layer, members) in enumerate(LAYERS):
        for m in members:
            out[m] = (i, layer)
    return out


def size(p: Path) -> int:
    if p.is_file():
        n = len(p.read_text(encoding="utf-8").split("\n"))
        sub = p.parent / p.stem
        if sub.is_dir():
            n += sum(len(f.read_text(encoding="utf-8").split("\n")) for f in sub.rglob("*.rs"))
        return n
    return sum(len(f.read_text(encoding="utf-8").split("\n")) for f in p.rglob("*.rs"))


def rewrite_tables(layers, budget) -> None:
    """Write LAYERS and BUDGET back into this file, each layer's modules sorted and wrapped."""
    me = Path(__file__)
    src = me.read_text(encoding="utf-8")
    out = ["LAYERS: list[tuple[str, list[str]]] = ["]
    for name, members in layers:
        words = [f'"{m}",' for m in sorted(members)]
        lines, cur = [], "       "
        for w in words:
            if len(cur) + 1 + len(w) > 98:
                lines.append(cur)
                cur = "       "
            cur += " " + w
        lines.append(cur)
        out.append(f'    ("{name}", [')
        out.extend(lines)
        out.append("    ]),")
    out.append("]")
    a = src.index("LAYERS: list[tuple[str, list[str]]] = [")
    b = src.index("\n]\n", a) + 3
    src = src[:a] + "\n".join(out) + "\n" + src[b:]
    out = ["BUDGET: dict[tuple[str, str], int] = {"]
    for (x, y), n in sorted(budget.items()):
        if n:
            out.append(f'    ("{x}", "{y}"): {n},')
    out.append("}")
    a = src.index("BUDGET: dict[tuple[str, str], int] = {")
    b = src.index("\n}\n", a) + 3
    src = src[:a] + "\n".join(out) + "\n" + src[b:]
    me.write_text(src, encoding="utf-8")


def runtime_crossings(mods) -> list[tuple[str, str, str]]:
    """(from, to, file:line) for every reference from a RUNTIME module to a module outside it."""
    rt = set(RUNTIME) | {"lib"}
    out = []
    for a, b, p, l in references(mods):
        if a in rt and a != "lib" and b not in rt:
            out.append((a, b, f"{p.relative_to(ROOT)}:{l}"))
    return out


def entry_crossings(mods) -> list[str]:
    """Every reference from outside the interp layer to an interp module other than its entry."""
    lo = layer_of()
    inside = {m for m, (_, layer) in lo.items() if layer == "interp"} - {ENTRY_MODULE}
    out = []
    for a, b, path, line in references(mods):
        if b in inside and lo.get(a, (0, ""))[1] != "interp":
            out.append(f"{path.relative_to(ROOT)}:{line} {a} -> {b}")
    files = []
    for d in DRIVER_FILES:
        f = SRC / d
        files += sorted(f.rglob("*.rs")) if f.is_dir() else [f] if f.exists() else []
    for f in files:
        text = blank_noise(f.read_text(encoding="utf-8"))
        for m in LOFT_PATH.finditer(text):
            if m.group(1) in inside:
                line = text.count("\n", 0, m.start()) + 1
                out.append(f"{f.relative_to(ROOT)}:{line} driver -> {m.group(1)}")
    return out


def set_entry_budget(n: int) -> None:
    path = Path(__file__)
    src = path.read_text(encoding="utf-8")
    src = re.sub(r"^ENTRY_BUDGET: int = \d+$", f"ENTRY_BUDGET: int = {n}", src, count=1, flags=re.M)
    path.write_text(src, encoding="utf-8")


def rewrite_runtime(members: list[str]) -> None:
    me = Path(__file__)
    src = me.read_text(encoding="utf-8")
    a = src.index("RUNTIME: list[str] = [")
    b = src.index("\n]\n", a) + 3
    words = [f'"{m}",' for m in sorted(set(members))]
    lines, cur = [], "   "
    for w in words:
        if len(cur) + 1 + len(w) > 98:
            lines.append(cur)
            cur = "   "
        cur += " " + w
    lines.append(cur)
    src = src[:a] + "RUNTIME: list[str] = [\n" + "\n".join(lines) + "\n]\n" + src[b:]
    me.write_text(src, encoding="utf-8")


def set_runtime_budget(n: int) -> None:
    me = Path(__file__)
    src = me.read_text(encoding="utf-8")
    src = re.sub(r"^RUNTIME_BUDGET: int = \d+$", f"RUNTIME_BUDGET: int = {n}", src, count=1, flags=re.M)
    me.write_text(src, encoding="utf-8")


def forbidden(lo, a: str, b: str) -> bool:
    """Is a reference from module `a` to module `b` one the layering forbids: upward in the list
    order, or between two SIBLINGS layers in either direction."""
    (ia, la), (ib, lb) = lo[a], lo[b]
    return ib > ia or (la, lb) in SIBLINGS or (lb, la) in SIBLINGS


def back_counts(mods) -> dict[tuple[str, str], int]:
    lo = layer_of()
    counts: dict[tuple[str, str], int] = defaultdict(int)
    for a, b, _p, _l in references(mods):
        if a in lo and b in lo and forbidden(lo, a, b):
            counts[(lo[a][1], lo[b][1])] += 1
    return counts


def main(argv):
    cmd = argv[1] if len(argv) > 1 else "check"
    if cmd in ("-h", "--help", "help"):
        print(__doc__)
        return 0
    mods = lib_modules()
    if cmd == "graph":
        edges = edge_counts(mods)
        if len(argv) > 2:
            m = argv[2]
            print(f"{m} -> " + "  ".join(f"{b}({n})" for b, n in sorted(edges[m].items(), key=lambda x: -x[1])))
            ins = {a: e[m] for a, e in edges.items() if m in e}
            print(f"{m} <- " + "  ".join(f"{a}({n})" for a, n in sorted(ins.items(), key=lambda x: -x[1])))
            return 0
        for a in sorted(edges):
            print(f"{a}: " + " ".join(f"{b}({n})" for b, n in sorted(edges[a].items(), key=lambda x: -x[1])))
        return 0
    if cmd == "scc":
        edges = edge_counts(mods)
        nodes = set(mods) | {"lib"}
        for comp in sorted(sccs(nodes, edges), key=len, reverse=True):
            if len(comp) > 1:
                lines = sum(size(mods[c]) for c in comp if c in mods)
                print(f"{len(comp)} modules, {lines} lines: {' '.join(comp)}")
        return 0
    if cmd == "move":
        mod, layer = argv[2], argv[3]
        names = [n for n, _ in LAYERS]
        if layer not in names:
            print(f"no layer {layer!r}; the layers are {' '.join(names)}")
            return 2
        layers = [(n, [m for m in ms if m != mod] + ([mod] if n == layer else [])) for n, ms in LAYERS]
        rewrite_tables(layers, BUDGET)
        print(f"{mod} -> {layer}; run `check` (and `lower` when a budget fell)")
        return 0
    if cmd == "lower":
        counts = back_counts(mods)
        new = dict(BUDGET)
        raised = []
        for key in set(counts) | set(BUDGET):
            have, allowed = counts.get(key, 0), BUDGET.get(key, 0)
            if have < allowed:
                print(f"{key[0]} -> {key[1]}: budget {allowed} -> {have}")
                new[key] = have
            elif have > allowed:
                raised.append(f"{key[0]} -> {key[1]}: {have} upward reference(s), budget {allowed}")
        if raised and "--relayer" in argv:
            total_now, total_was = sum(counts.values()), sum(BUDGET.values())
            if total_now < total_was:
                for key in counts:
                    if counts[key] > BUDGET.get(key, 0):
                        print(f"{key[0]} -> {key[1]}: budget {BUDGET.get(key, 0)} -> {counts[key]} "
                              f"(re-layered; total {total_was} -> {total_now})")
                        new[key] = counts[key]
                raised = []
            else:
                print(f"--relayer refused: the total would go {total_was} -> {total_now}")
        rewrite_tables(LAYERS, new)
        have = len(runtime_crossings(mods))
        if have < RUNTIME_BUDGET:
            print(f"runtime: budget {RUNTIME_BUDGET} -> {have}")
            set_runtime_budget(have)
        elif have > RUNTIME_BUDGET:
            raised.append(f"runtime: {have} reference(s) out of the runtime set, budget {RUNTIME_BUDGET}")
        have = len(entry_crossings(mods))
        if have < ENTRY_BUDGET:
            print(f"entry: budget {ENTRY_BUDGET} -> {have}")
            set_entry_budget(have)
        elif have > ENTRY_BUDGET:
            raised.append(f"entry: {have} reference(s) past `{ENTRY_MODULE}`, budget {ENTRY_BUDGET}")
        for r in raised:
            print(f"NOT raised — cut these instead: {r}")
        return 1 if raised else 0
    if cmd in ("runtime-add", "runtime-drop"):
        mod = argv[2]
        if mod not in mods:
            print(f"no module {mod!r} in lib.rs")
            return 2
        members = set(RUNTIME) | {mod} if cmd == "runtime-add" else set(RUNTIME) - {mod}
        rewrite_runtime(sorted(members))
        print(f"{mod} {'in' if cmd == 'runtime-add' else 'out of'} the runtime set; run `lower`")
        return 0
    if cmd == "runtime":
        cross = runtime_crossings(mods)
        pairs = defaultdict(list)
        for a, b, site in cross:
            pairs[(a, b)].append(site)
        print(f"{len(cross)} reference(s) out of the runtime set over {len(pairs)} module pair(s), "
              f"budget {RUNTIME_BUDGET}")
        for (a, b), sites in sorted(pairs.items(), key=lambda x: -len(x[1])):
            print(f"  {a} -> {b}: {len(sites)}")
            if "-v" in argv:
                for site in sites:
                    print(f"      {site}")
        return 0
    if cmd == "sites":
        a, b = argv[2], argv[3]
        for x, y, p, l in references(mods):
            if x == a and y == b:
                print(f"{p.relative_to(ROOT)}:{l}")
        return 0
    if cmd == "selftest":
        global SIBLINGS
        saved = SIBLINGS
        SIBLINGS = [("x", "y")]
        lo = {"a": (0, "low"), "b": (1, "x"), "c": (2, "y"), "d": (3, "top")}
        # A lower layer naming a higher one is forbidden; a higher naming a lower is not,
        # except between siblings, where neither direction is allowed.
        cases = [("a", "b", True), ("b", "a", False), ("c", "a", False), ("b", "c", True),
                 ("c", "b", True), ("d", "a", False), ("b", "d", True)]
        bad = [(a, b) for a, b, want in cases if forbidden(lo, a, b) != want]
        SIBLINGS = saved
        print("selftest:", "ok" if not bad else f"WRONG for {bad}")
        return 1 if bad else 0
    if cmd == "check":
        lo = layer_of()
        bad = 0
        verbose = "-v" in argv
        unassigned = sorted(set(mods) - set(lo))
        if unassigned:
            print(f"unassigned modules ({len(unassigned)}): {' '.join(unassigned)}")
            print("  add each to the layer it belongs in (LAYERS in scripts/crate_layers.py)")
            bad = 1
        stale = sorted(m for m in lo if m != "lib" and m not in mods)
        if stale:
            print(f"LAYERS names modules lib.rs no longer declares: {' '.join(stale)}")
            bad = 1
        back = defaultdict(list)
        for a, b, p, l in references(mods):
            if a in lo and b in lo and forbidden(lo, a, b):
                back[(lo[a][1], lo[b][1])].append(f"{p.relative_to(ROOT)}:{l} {a} -> {b}")
        for key in sorted(set(back) | set(BUDGET)):
            sites = back.get(key, [])
            allowed = BUDGET.get(key, 0)
            if len(sites) > allowed:
                bad = 1
                print(f"{key[0]} -> {key[1]}: {len(sites)} forbidden reference(s), budget {allowed}: "
                      "a lower layer may not name a higher one, nor a layer its sibling")
                for s in sites:
                    print(f"    {s}")
            elif len(sites) < allowed:
                bad = 1
                print(f"{key[0]} -> {key[1]}: {len(sites)} upward reference(s), budget {allowed}: "
                      f"lower BUDGET[({key[0]!r}, {key[1]!r})] to {len(sites)}")
            elif verbose:
                print(f"{key[0]} -> {key[1]}: {len(sites)} upward reference(s)")
                for s in sites:
                    print(f"    {s}")
        missing = sorted(m for m in RUNTIME if m not in mods)
        if missing:
            print(f"RUNTIME names modules lib.rs no longer declares: {' '.join(missing)}")
            bad = 1
        cross = runtime_crossings(mods)
        if len(cross) > RUNTIME_BUDGET:
            bad = 1
            print(f"runtime: {len(cross)} reference(s) out of the runtime set, budget "
                  f"{RUNTIME_BUDGET}: a runtime module may name only runtime modules")
            for a, b, site in cross:
                print(f"    {site} {a} -> {b}")
        elif len(cross) < RUNTIME_BUDGET:
            bad = 1
            print(f"runtime: {len(cross)} reference(s) out of the runtime set, budget "
                  f"{RUNTIME_BUDGET}: lower RUNTIME_BUDGET to {len(cross)} (`lower`)")
        if ENTRY_MODULE not in mods:
            print(f"ENTRY_MODULE {ENTRY_MODULE!r} is not a module lib.rs declares")
            bad = 1
        entry = entry_crossings(mods)
        if len(entry) > ENTRY_BUDGET:
            bad = 1
            print(f"entry: {len(entry)} reference(s) reach an interpreter module past "
                  f"`{ENTRY_MODULE}`, budget {ENTRY_BUDGET}: name `{ENTRY_MODULE}::…` instead")
            for site in entry:
                print(f"    {site}")
        elif len(entry) < ENTRY_BUDGET:
            bad = 1
            print(f"entry: {len(entry)} reference(s) past `{ENTRY_MODULE}`, budget {ENTRY_BUDGET}: "
                  f"lower ENTRY_BUDGET to {len(entry)} (`lower`)")
        elif verbose and entry:
            print(f"entry: {len(entry)} reference(s) past `{ENTRY_MODULE}`")
            for site in entry:
                print(f"    {site}")
        return bad
    print(__doc__)
    return 2


if __name__ == "__main__":
    sys.exit(main(sys.argv))
