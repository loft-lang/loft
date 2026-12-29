#!/usr/bin/env python3
"""The `LOFT_*` switches the Rust reads and loft in loft does not, by what becomes of them.

From the root of the repository: `switches.py` counts them, `switches.py <class>` lists one class.
PORT_WORK.md Part 13, 11 d says what is done about each class."""
import re
import subprocess
import sys

READ = r'(env_|switch|getenv|var)[a-z_]*\( *"(LOFT_[A-Z0-9_]+)"'
BEFORE = re.compile(r"LOFT_(NO_|RECORDS_|C_OWN_|C_FIRST|C_STALE|FRESH_BIND|ARM_FREES|.*_INJECT|.*_VIEW_FREES|.*_DISPLACED_FREE"
                    r"|.*_LEFT_ASSOC|AMP_FIELD_ONLY|PLN25_OFF|ALLOC_INIT_REF|MID_RETURN_PRUNE|WORK_BUFFER_NULL|WALK_LOUD"
                    r"|HEAD_CELL|TAIL_READS|STRUCT_ELEMENT|TEMP_NULL|RECLAIM_KEEPS|LIFT_LET_GO|RENUMBER_VARS|PIN_RETURN|LINK_ALL)")
WHY = re.compile(r"LOFT_(TRACE_|DUMP_(LINK|READS|VARS|SNAPSHOT)|DBG_|DECODE_|F[12]_|AUDIT_|TRET_|TRA_|.*_CENSUS|VAR_|IR"
                 r"|C_(IR|WHERE|DEBUG|REFUSE|TRACE)|PROBE_|MATERIALIZE_DUMP|COPY_DUMP|PURE_REUSE|DEBUG_F8|RETURN_DRIFT|PASS2"
                 r"|SKIPFREE|MV_DEP|REST_ORACLE|SLOT_LOG|DISPATCH_DEBUG|RELOAD_DEBUG|STUB_DEBUG|ITERATE_TRACE|LASTUSE)")
RUST = re.compile(r"LOFT_(BLESS|HOSTED|CGEN|EMIT_FROM|CODEGEN_STORE|STDLIB_|FORCE_|NATIVE_(CABI|KEEP)|LOADER|TIMING|BUILD_TIMES"
                  r"|TEST_RECOMPILE|WORKER_EXE|TMPFS|MAX_OPS|DEFAULT_DIR|SPATIAL_POINTS|TIMEOUT_CLEAN|INLINE_COUNT|MOVE_ELIDE"
                  r"|OWN_|COLD_INT|C_TAIL|WIDTH_ASSERT|STRICT_SCHEMA)")
FAULT = {"LOFT_TRACE_COPY", "LOFT_TRACE_CR", "LOFT_TRACE_VADD", "LOFT_TRACE_ASSERTS", "LOFT_STACK_CENSUS",
         "LOFT_DROP_COPY_CENSUS", "LOFT_TRACE_NATIVE_GATE"}


def grep(what, *where):
    out = subprocess.run(["git", "grep", "-hoE", what, "--", *where], capture_output=True, text=True, check=False).stdout
    return set(re.findall(r"LOFT_[A-Z0-9_]+", out))


def judged(name):
    if name in FAULT:
        return "fault"
    for label, rule in (("before", BEFORE), ("rust", RUST), ("why", WHY)):
        if rule.match(name):
            return label
    return "fault"


def main():
    rust = grep(READ, "src/*.rs", "src/c/*.h")
    port = grep("LOFT_[A-Z0-9_]+", "selfhost/src", "selfhost/crt", "selfhost/front", "lib/loft_*", "src/c/*.h", "src/c/*.c")
    classes = {"fault": [], "why": [], "before": [], "rust": []}
    for name in sorted(rust - port):
        classes[judged(name)].append(name)
    if len(sys.argv) > 1:
        print("\n".join(classes[sys.argv[1]]))
        return
    print(f"{len(rust)} read by the Rust, {len(rust - port)} by it alone")
    for label, says in (("fault", "find a fault in a program or in the memory it uses"),
                        ("why", "tell why the compiler decided so"),
                        ("before", "put a cure or an improvement off, or a fault in"),
                        ("rust", "belong to the Rust's own build, cache, tests or bridge")):
        print(f"  {len(classes[label]):4} {label}: {says}")


main()
