#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""Prove that a loft-in-loft tool built through `lil_elab` -> `lil_middle` -> `cgen` -> `cc` works and agrees with the Rust-built tool.

    python3 selfhost/bench/self_compile.py [cgen|lil_vm|lil_middle|lil_elab] [--self] [--ship]
    make self-compile ARGS="cgen --self"

Pipeline:
  1. Ensure S1 check tools (`lil_elab`, `lil_middle`, `lil_vm`, `cgen`) and `std.store`.
  2. Elaborate the target tool's loft source closure with `lil_elab` -> `<tool>.raw.store`.
  3. Close `<tool>.raw.store` with `lil_middle --close` -> `<tool>.closed.store`.
  4. Write split C11 units with `LOFT_C_UNITS=1 cgen` -> `<tool>_split.c`.
  5. Compile and link `<tool>_split.c` with `cc -O1 -std=c11` -> `<tool>_self`.
  6. Compare `<tool>_self` against the Rust-built `<tool>` over the 10 corpus programs
     (and compile + run each `cgen_self` C unit).
  7. With `--self`, also compare `<tool>_self` against the Rust-built `<tool>` over `<tool>`'s
     own source / store (`C(S2) = C(S1)`).

Exits 0 only when every requested comparison ran and matched byte-for-byte; prints the first
differing line when any comparison disagrees, prints what was not run, and reports wall time
and peak RSS per stage.
"""
import argparse
import concurrent.futures as cf
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time

BENCH_DIR = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(BENCH_DIR))
sys.path.insert(0, BENCH_DIR)
sys.path.insert(0, os.path.join(ROOT, "scripts"))
import scratch  # noqa: E402
import suite_pin  # noqa: E402
import verdict_cache  # noqa: E402

CGEN_LIBS = [
    "--lib", "selfhost/crt/src",
    "--lib", "lib/loft_ir/src",
    "--lib", "lib/loft_opt/src",
    "--lib", "lib/loft_bgen/src",
    "--lib", "lib/loft_cgen/src",
]

STAGE_LIBS = [
    "--lib", "selfhost/src",
    "--lib", "selfhost/crt/src",
    "--lib", "lib/loft_syntax/src",
    "--lib", "lib/loft_testkit/src",
    "--lib", "lib/loft_ir/src",
    "--lib", "lib/loft_opt/src",
    "--lib", "lib/loft_bgen/src",
    "--lib", "lib/loft_vm/src",
    "--lib", "lib/loft_cgen/src",
]

TOOLS = {
    "cgen": ("selfhost/front/cgen.loft", CGEN_LIBS),
    "lil_vm": ("selfhost/bench/lil_vm.loft", STAGE_LIBS),
    "lil_middle": ("selfhost/bench/lil_middle.loft", STAGE_LIBS),
    "lil_elab": ("selfhost/bench/lil_elab.loft", STAGE_LIBS),
}

CORPUS_SCRIPTS = [
    ("01-integers", "tests/scripts/01-integers.loft"),
    ("05-enums", "tests/scripts/05-enums.loft"),
    ("06-structs", "tests/scripts/06-structs.loft"),
    ("09-lambdas", "tests/scripts/09-lambdas.loft"),
    ("11-vectors", "tests/scripts/11-vectors.loft"),
    ("1001-any-all-count-if-closure-predicate", "tests/scripts/1001-any-all-count-if-closure-predicate.loft"),
    ("1026-generic-discharged-null-return", "tests/scripts/1026-generic-discharged-null-return.loft"),
]

CORPUS_SUITE = [
    ("slice-value", "rules/collections/Slice-Value/a-slice-that-replaces-what-it-reads-keeps-its-elements.loft"),
    ("narrow-stride", "rules/heap/H-Stride/a-narrow-element-is-made-copied-and-read-at-its-own-width.loft"),
    ("early-return-buf", "rules/calls/F-Ret/an-early-return-beside-two-calls-that-take-a-buffer.loft"),
]


def first_diff_line(a_text, b_text):
    """Return `(1_indexed_line, a_line, b_line)` for the first difference, or `None` if identical."""
    if a_text == b_text:
        return None
    a_lines = a_text.splitlines()
    b_lines = b_text.splitlines()
    limit = min(len(a_lines), len(b_lines))
    for i in range(limit):
        if a_lines[i] != b_lines[i]:
            return (i + 1, a_lines[i], b_lines[i])
    if len(a_lines) != len(b_lines):
        a_extra = a_lines[limit] if limit < len(a_lines) else "<EOF>"
        b_extra = b_lines[limit] if limit < len(b_lines) else "<EOF>"
        return (limit + 1, a_extra, b_extra)
    return (max(1, limit), "<trailing-newline-diff>", "<trailing-newline-diff>")


def read_proc_rss_kb(pid):
    peak = 0
    try:
        with open(f"/proc/{pid}/status", "r", encoding="utf-8") as fh:
            for ln in fh:
                if ln.startswith("VmHWM:") or ln.startswith("VmRSS:"):
                    parts = ln.split()
                    if len(parts) >= 2 and parts[1].isdigit():
                        peak = max(peak, int(parts[1]))
    except OSError:
        pass
    return peak


def run_stage(label, cmd, env, stages_out, extra_env=None, rss_cap_mib=0.0, timeout_s=3600, tmp_dir=None):
    run_env = dict(env)
    if extra_env:
        run_env.update(extra_env)
    t0 = time.monotonic()
    with tempfile.NamedTemporaryFile(mode="w+", encoding="utf-8", dir=tmp_dir, delete=False) as fout, \
         tempfile.NamedTemporaryFile(mode="w+", encoding="utf-8", dir=tmp_dir, delete=False) as ferr:
        out_path, err_path = fout.name, ferr.name
        proc = subprocess.Popen(
            cmd, cwd=ROOT, env=run_env, stdout=fout, stderr=ferr, start_new_session=True,
        )
        peak_kb = 0
        reason = None
        while proc.poll() is None:
            rss_kb = read_proc_rss_kb(proc.pid)
            if rss_kb > peak_kb:
                peak_kb = rss_kb
            dt = time.monotonic() - t0
            if rss_cap_mib > 0 and (peak_kb / 1024.0) > rss_cap_mib:
                reason = f"exceeded RSS cap ({peak_kb / 1024.0:.1f} MiB > {rss_cap_mib:.0f} MiB)"
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except OSError:
                    pass
                break
            if timeout_s > 0 and dt > timeout_s:
                reason = f"exceeded time limit ({dt:.1f}s > {timeout_s}s)"
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except OSError:
                    pass
                break
            time.sleep(0.1)
        rc = proc.wait()
        peak_kb = max(peak_kb, read_proc_rss_kb(proc.pid))
    dt = time.monotonic() - t0
    peak_mib = peak_kb / 1024.0
    out_txt = open(out_path, encoding="utf-8", errors="replace").read()
    err_txt = open(err_path, encoding="utf-8", errors="replace").read()
    for p in (out_path, err_path):
        try:
            os.unlink(p)
        except OSError:
            pass
    stages_out.append((label, dt, peak_mib, rc if reason is None else -1))
    if reason is not None:
        print(f"[FAIL] {label}: {reason} after {dt:.2f}s (peak {peak_mib:.1f} MiB)", flush=True)
        return False, out_txt, err_txt
    if rc != 0:
        detail = (out_txt + "\n" + err_txt).strip()[-1000:]
        print(f"[FAIL] {label}: rc={rc} in {dt:.2f}s (peak {peak_mib:.1f} MiB)\n{detail}", flush=True)
        return False, out_txt, err_txt
    print(f"[OK] {label}: {dt:.2f}s, peak RSS {peak_mib:.1f} MiB", flush=True)
    return True, out_txt, err_txt


def compile_split_units(split_c_path, out_bin, runtime_dir, env, jobs, stages_out):
    t0 = time.monotonic()
    with open(split_c_path, "rb") as fh:
        c_bytes = fh.read()
    if not c_bytes.startswith(b"/*@LOFT_UNIT "):
        rc_c, bin_p, err_c, _ = scratch.compile_emitted_c(ROOT, split_c_path, runtime_dir, env, 900)
        dt = time.monotonic() - t0
        stages_out.append(("cc (single unit + link)", dt, 0.0, rc_c))
        if rc_c != 0:
            print(f"[FAIL] cc single unit: {err_c}", flush=True)
            return False
        shutil.copy2(bin_p, out_bin)
        print(f"[OK] cc (single unit + link): {dt:.2f}s -> {out_bin}", flush=True)
        return True

    parts = [p for p in c_bytes.decode("utf-8").split("/*@LOFT_UNIT ") if p]
    units_dir = split_c_path + ".units"
    shutil.rmtree(units_dir, ignore_errors=True)
    os.makedirs(units_dir, exist_ok=True)
    flags = ("-O1", "-std=c11", "-w")

    def compile_one(item):
        idx_u, part = item
        head, _, body = part.partition("*/\n")
        role = head.strip()
        define = "-DLOFT_SPLIT_OWN" if role == "shared" else "-DLOFT_SPLIT_USE"
        uc = os.path.join(units_dir, f"u_{idx_u:03d}.c")
        uo = os.path.join(units_dir, f"u_{idx_u:03d}.o")
        with open(uc, "w", encoding="utf-8") as ufh:
            ufh.write(body)
        pc = subprocess.run(
            ["cc", *flags, define, f"-I{runtime_dir}", "-c", uc, "-o", uo],
            cwd=ROOT, env=env, capture_output=True, text=True,
        )
        if pc.returncode != 0:
            raise RuntimeError(f"cc failed on split unit {idx_u} ({role}):\n{pc.stderr}")
        return uo

    try:
        with cf.ThreadPoolExecutor(max_workers=jobs) as ex:
            objs = list(ex.map(compile_one, enumerate(parts)))
        unit_links = scratch.extract_unit_link_inputs(c_bytes, root=ROOT, runtime_dir=runtime_dir, env=env)
        pl = subprocess.run(
            ["cc", *flags, *objs, *unit_links, "-lm", "-lpthread", "-ldl", "-o", out_bin],
            cwd=ROOT, env=env, capture_output=True, text=True,
        )
        if pl.returncode != 0:
            raise RuntimeError(f"cc link failed:\n{pl.stderr}")
    except RuntimeError as exc:
        dt = time.monotonic() - t0
        stages_out.append((f"cc ({len(parts)} split units + link)", dt, 0.0, 1))
        print(f"[FAIL] {exc}", flush=True)
        return False

    dt = time.monotonic() - t0
    stages_out.append((f"cc ({len(objs)} split units + link)", dt, 0.0, 0))
    print(f"[OK] cc -std=c11 ({len(objs)} split units, {jobs} workers + link): {dt:.2f}s -> {out_bin}", flush=True)
    return True


def corpus_entries(suite_dir):
    out = []
    for name, rel in CORPUS_SCRIPTS:
        out.append((name, os.path.join(ROOT, rel), rel, False))
    for name, rel in CORPUS_SUITE:
        full = os.path.join(suite_dir, rel) if suite_dir else ""
        out.append((name, full, f"loft-suite/{rel}", True))
    return out


def compare_pair(name, display, rust_text, self_text, failures):
    diff = first_diff_line(rust_text, self_text)
    if diff is None:
        lines = len(rust_text.splitlines())
        print(f"  [SAME] {name} ({display}): {lines} lines, {len(rust_text)} bytes", flush=True)
        return True
    ln, r_line, s_line = diff
    print(
        f"  [DIFFER] {name} ({display}): first differing line {ln}:\n"
        f"    rust: {r_line}\n"
        f"    self: {s_line}",
        flush=True,
    )
    failures.append(f"{name} (line {ln})")
    return False


def prove_tool(tool, args, base_env, suite_dir):
    src_rel, libs = TOOLS[tool]
    if args.work_dir:
        work = os.path.abspath(args.work_dir)
        os.makedirs(work, exist_ok=True)
    else:
        work_root = os.path.join(ROOT, "target", "self-compile")
        os.makedirs(work_root, exist_ok=True)
        work = tempfile.mkdtemp(prefix=f"{tool}-", dir=work_root)
    keep_work = bool(args.work_dir) or args.keep
    tmp_dir = os.path.join(work, "tmp")
    os.makedirs(tmp_dir, exist_ok=True)
    env = dict(base_env)
    env["TMPDIR"] = tmp_dir
    env["LOFT_TMPDIR"] = tmp_dir
    stages_out = []
    failures = []
    not_run = []
    t_total0 = time.monotonic()

    try:
        loft_bin = os.path.abspath(args.loft)
        if not os.path.isfile(loft_bin):
            print(f"[FAIL] missing Rust loft binary at {loft_bin}", flush=True)
            return 2

        std_store = os.path.join(work, "std.store")
        verdict_cache.ensure_std_store(ROOT, loft_bin, env, std_store)

        built = {}
        for t in ("lil_elab", "lil_middle", "lil_vm", "cgen"):
            built[t] = scratch.build_tool(ROOT, loft_bin, t, env)

        elab = built["lil_elab"]
        middle = built["lil_middle"]
        rust_vm = built["lil_vm"]
        rust_cgen = built["cgen"]
        runtime_dir = os.path.join(ROOT, "src", "c")
        ship_flag = ["--ship"] if args.ship else []

        raw_store = os.path.join(work, f"{tool}.raw.store")
        closed_store = os.path.join(work, f"{tool}.closed.store")
        split_c = os.path.join(work, f"{tool}_split.c")
        self_bin = os.path.join(work, f"{tool}_self")

        entries = corpus_entries(suite_dir)
        all_corpus_names = [e[0] for e in entries]
        self_label = f"{tool} (--self: {src_rel})"

        print(f"=== [{tool}] 1/5 elaborate {src_rel} ===", flush=True)
        ok, _, _ = run_stage(
            f"lil_elab({tool})",
            [elab, "--emit-raw", "--mode", "pure", *ship_flag, "--no-warnings", *libs, raw_store, src_rel, std_store],
            env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir,
        )
        if not ok:
            not_run.extend([f"close({tool})", f"cgen({tool})", f"cc({tool})", *all_corpus_names, self_label])
            return finish_report(tool, stages_out, failures + [f"lil_elab({tool})"], not_run, t_total0, True)

        print(f"=== [{tool}] 2/5 close {tool}.raw.store ===", flush=True)
        ok, _, _ = run_stage(
            f"lil_middle({tool})",
            [middle, "--close", *ship_flag, raw_store, closed_store, std_store],
            env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir,
        )
        if not ok:
            not_run.extend([f"cgen({tool})", f"cc({tool})", *all_corpus_names, self_label])
            return finish_report(tool, stages_out, failures + [f"lil_middle({tool})"], not_run, t_total0, True)

        print(f"=== [{tool}] 3/5 write split C for {tool}.closed.store ===", flush=True)
        ok, _, _ = run_stage(
            f"cgen({tool})",
            [rust_cgen, *ship_flag, closed_store, split_c, runtime_dir],
            env, stages_out, extra_env={"LOFT_C_UNITS": "1"}, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir,
        )
        if not ok:
            not_run.extend([f"cc({tool})", *all_corpus_names, self_label])
            return finish_report(tool, stages_out, failures + [f"cgen({tool})"], not_run, t_total0, True)

        print(f"=== [{tool}] 4/5 compile {tool}_self with cc ===", flush=True)
        if not compile_split_units(split_c, self_bin, runtime_dir, env, args.jobs, stages_out):
            not_run.extend([*all_corpus_names, self_label])
            return finish_report(tool, stages_out, failures + [f"cc({tool})"], not_run, t_total0, True)

        print(f"=== [{tool}] 5/5 compare {tool}_self vs Rust-built {tool} over 10 corpus programs ===", flush=True)
        comp_dir = os.path.join(work, "compare")
        os.makedirs(comp_dir, exist_ok=True)
        missing_corpus = False
        suite_manifest_rows = []

        t_comp0 = time.monotonic()
        for name, full_path, display, is_suite_test in entries:
            if not full_path or not os.path.isfile(full_path):
                print(f"  [NOT RUN] {name}: missing {display}", flush=True)
                not_run.append(f"{name} (missing {display})")
                missing_corpus = True
                continue
            c_raw = os.path.join(comp_dir, f"{name}.raw.store")
            c_closed = os.path.join(comp_dir, f"{name}.closed.store")

            if tool == "lil_elab":
                s_raw = os.path.join(comp_dir, f"{name}.self.raw.store")
                s_closed = os.path.join(comp_dir, f"{name}.self.closed.store")
                c_rust = os.path.join(comp_dir, f"{name}.rust.c")
                c_self = os.path.join(comp_dir, f"{name}.self.c")
                subprocess.run([elab, "--emit-raw", "--mode", "pure", "--no-warnings", c_raw, full_path, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([self_bin, "--emit-raw", "--mode", "pure", "--no-warnings", s_raw, full_path, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([middle, "--close", c_raw, c_closed, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([middle, "--close", s_raw, s_closed, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([rust_cgen, c_closed, c_rust, runtime_dir], cwd=ROOT, env=env, check=True)
                subprocess.run([rust_cgen, s_closed, c_self, runtime_dir], cwd=ROOT, env=env, check=True)
                compare_pair(name, display, open(c_rust, encoding="utf-8").read(), open(c_self, encoding="utf-8").read(), failures)
            elif tool == "lil_middle":
                s_closed = os.path.join(comp_dir, f"{name}.self.closed.store")
                c_rust = os.path.join(comp_dir, f"{name}.rust.c")
                c_self = os.path.join(comp_dir, f"{name}.self.c")
                subprocess.run([elab, "--emit-raw", "--mode", "pure", "--no-warnings", c_raw, full_path, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([middle, "--close", c_raw, c_closed, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([self_bin, "--close", c_raw, s_closed, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([rust_cgen, c_closed, c_rust, runtime_dir], cwd=ROOT, env=env, check=True)
                subprocess.run([rust_cgen, s_closed, c_self, runtime_dir], cwd=ROOT, env=env, check=True)
                compare_pair(name, display, open(c_rust, encoding="utf-8").read(), open(c_self, encoding="utf-8").read(), failures)
            elif tool == "lil_vm":
                subprocess.run([elab, "--emit-raw", "--mode", "pure", "--no-warnings", c_raw, full_path, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([middle, "--close", c_raw, c_closed, std_store], cwd=ROOT, env=env, check=True)
                if is_suite_test:
                    suite_manifest_rows.append((name, display, full_path, c_closed))
                else:
                    p1 = subprocess.run([rust_vm, "--pure", c_closed, full_path], cwd=ROOT, env=env, capture_output=True, text=True)
                    p2 = subprocess.run([self_bin, "--pure", c_closed, full_path], cwd=ROOT, env=env, capture_output=True, text=True)
                    r_out = f"rc={p1.returncode}\n{p1.stdout}{p1.stderr}"
                    s_out = f"rc={p2.returncode}\n{p2.stdout}{p2.stderr}"
                    if p2.returncode != 0:
                        failures.append(f"{name} (lil_vm_self rc={p2.returncode})")
                    compare_pair(name, display, r_out, s_out, failures)
            else:  # cgen
                c_rust = os.path.join(comp_dir, f"{name}.rust.c")
                c_self = os.path.join(comp_dir, f"{name}.self.c")
                subprocess.run([elab, "--emit-raw", "--mode", "pure", "--no-warnings", c_raw, full_path, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([middle, "--close", c_raw, c_closed, std_store], cwd=ROOT, env=env, check=True)
                subprocess.run([rust_cgen, c_closed, c_rust, runtime_dir], cwd=ROOT, env=env, check=True)
                subprocess.run([self_bin, c_closed, c_self, runtime_dir], cwd=ROOT, env=env, check=True)
                same = compare_pair(name, display, open(c_rust, encoding="utf-8").read(), open(c_self, encoding="utf-8").read(), failures)
                if same and not args.no_run_corpus:
                    rc_c, bin_p, err_c, _ = scratch.compile_emitted_c(ROOT, c_self, runtime_dir, env, 120)
                    if rc_c != 0:
                        print(f"  [FAIL] cc failed on {name}: {err_c}", flush=True)
                        failures.append(f"{name} (cc rc={rc_c})")
                    elif not is_suite_test:
                        pr = subprocess.run([bin_p], cwd=ROOT, env=env, capture_output=True, text=True, timeout=60)
                        if pr.returncode != 0:
                            print(f"  [FAIL] execution failed on {name}: rc={pr.returncode}\n{pr.stderr}", flush=True)
                            failures.append(f"{name} (run rc={pr.returncode})")

        if tool == "lil_vm" and suite_manifest_rows:
            manifest = os.path.join(comp_dir, "suite_tests.manifest")
            with open(manifest, "w", encoding="utf-8") as mfh:
                for _, _, fp, cl in suite_manifest_rows:
                    mfh.write(f"{fp}\t{cl}\n")
            p1 = subprocess.run([rust_vm, "--batch-run", manifest, std_store], cwd=ROOT, env=env, capture_output=True, text=True)
            p2 = subprocess.run([self_bin, "--batch-run", manifest, std_store], cwd=ROOT, env=env, capture_output=True, text=True)
            names = ", ".join(r[0] for r in suite_manifest_rows)
            compare_pair("suite-batch", names, f"rc={p1.returncode}\n{p1.stdout}", f"rc={p2.returncode}\n{p2.stdout}", failures)
            if p2.returncode != 0:
                failures.append(f"suite-batch (lil_vm_self rc={p2.returncode})")

        stages_out.append((f"corpus-10({tool})", time.monotonic() - t_comp0, 0.0, 0 if not failures else 1))

        if args.self_source:
            print(f"=== [{tool}] bonus --self: compare over {src_rel} itself ===", flush=True)
            if tool == "cgen":
                s1_c = os.path.join(comp_dir, "self_from_rust.c")
                s2_c = os.path.join(comp_dir, "self_from_lil.c")
                ok1, _, _ = run_stage(f"rust_cgen({src_rel})", [rust_cgen, *ship_flag, closed_store, s1_c, runtime_dir], env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir)
                ok2, _, _ = run_stage(f"cgen_self({src_rel})", [self_bin, *ship_flag, closed_store, s2_c, runtime_dir], env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir)
                if ok1 and ok2:
                    compare_pair(f"{tool}-self", src_rel, open(s1_c, encoding="utf-8").read(), open(s2_c, encoding="utf-8").read(), failures)
                else:
                    failures.append(f"{tool}-self")
            elif tool == "lil_middle":
                s2_closed = os.path.join(comp_dir, f"{tool}_from_self.closed.store")
                s1_c = os.path.join(comp_dir, f"{tool}_from_rust_mid.c")
                s2_c = os.path.join(comp_dir, f"{tool}_from_self_mid.c")
                ok2, _, _ = run_stage(f"lil_middle_self({src_rel})", [self_bin, "--close", *ship_flag, raw_store, s2_closed, std_store], env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir)
                if ok2:
                    ok_c1, _, _ = run_stage(f"cgen(rust_{tool})", [rust_cgen, *ship_flag, closed_store, s1_c, runtime_dir], env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir)
                    ok_c2, _, _ = run_stage(f"cgen(self_{tool})", [rust_cgen, *ship_flag, s2_closed, s2_c, runtime_dir], env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir)
                    if ok_c1 and ok_c2:
                        compare_pair(f"{tool}-self", src_rel, open(s1_c, encoding="utf-8").read(), open(s2_c, encoding="utf-8").read(), failures)
                    else:
                        failures.append(f"{tool}-self")
                else:
                    failures.append(f"{tool}-self")
            elif tool == "lil_elab":
                s2_raw = os.path.join(comp_dir, f"{tool}_from_self.raw.store")
                ok2, _, _ = run_stage(
                    f"lil_elab_self({src_rel})",
                    [self_bin, "--emit-raw", "--mode", "pure", *ship_flag, "--no-warnings", *libs, s2_raw, src_rel, std_store],
                    env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir,
                )
                if ok2:
                    ok_d1, d1, _ = run_stage(f"defs(rust_{tool})", [middle, "--defs", raw_store, "program", std_store], env, stages_out, tmp_dir=tmp_dir)
                    ok_d2, d2, _ = run_stage(f"defs(self_{tool})", [middle, "--defs", s2_raw, "program", std_store], env, stages_out, tmp_dir=tmp_dir)
                    if ok_d1 and ok_d2:
                        compare_pair(f"{tool}-self", src_rel, d1, d2, failures)
                    else:
                        failures.append(f"{tool}-self")
                else:
                    failures.append(f"{tool}-self")
            else:  # lil_vm
                ok_d1, d1_out, d1_err = run_stage(
                    f"rust_vm(--dump {src_rel})",
                    [rust_vm, "--dump", closed_store],
                    env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir,
                )
                ok_d2, d2_out, d2_err = run_stage(
                    f"lil_vm_self(--dump {src_rel})",
                    [self_bin, "--dump", closed_store],
                    env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir,
                )
                if ok_d1 and ok_d2:
                    compare_pair(f"{tool}-self-dump", src_rel, d1_out + d1_err, d2_out + d2_err, failures)
                else:
                    failures.append(f"{tool}-self-dump")
                guest_closed = os.path.join(comp_dir, "01-integers.closed.store")
                guest_src = os.path.join(ROOT, "tests/scripts/01-integers.loft")
                if os.path.isfile(guest_closed) and os.path.isfile(guest_src):
                    ok_v1, v1_out, v1_err = run_stage(
                        f"rust_vm(vm-in-vm 01-integers)",
                        [rust_vm, "--pure", closed_store, os.path.join(ROOT, src_rel), "--pure", guest_closed, guest_src],
                        env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir,
                    )
                    ok_v2, v2_out, v2_err = run_stage(
                        f"lil_vm_self(vm-in-vm 01-integers)",
                        [self_bin, "--pure", closed_store, os.path.join(ROOT, src_rel), "--pure", guest_closed, guest_src],
                        env, stages_out, rss_cap_mib=args.rss_cap_mib, timeout_s=args.timeout, tmp_dir=tmp_dir,
                    )
                    if ok_v1 and ok_v2:
                        compare_pair(f"{tool}-self-run", src_rel, v1_out + v1_err, v2_out + v2_err, failures)
                    else:
                        failures.append(f"{tool}-self-run")
        else:
            not_run.append(f"{self_label} (pass --self)")

        return finish_report(tool, stages_out, failures, not_run, t_total0, missing_corpus)
    finally:
        if not keep_work:
            shutil.rmtree(work, ignore_errors=True)


def finish_report(tool, stages_out, failures, not_run, t_total0, fail_on_not_run):
    total_s = time.monotonic() - t_total0
    max_mib = max((m for _, _, m, _ in stages_out), default=0.0)
    print(f"\n=== [{tool}] cost in time and memory ===", flush=True)
    for label, dt, mib, _ in stages_out:
        mem_str = f"{mib:.1f} MiB" if mib > 0 else "—"
        print(f"  {label:32s}  {dt:8.2f} s  peak {mem_str}", flush=True)
    print(f"  {'total':32s}  {total_s:8.2f} s  max peak {max_mib:.1f} MiB", flush=True)
    if not_run:
        print("not run: " + "; ".join(not_run), flush=True)
    else:
        print("not run: none", flush=True)
    if failures:
        print(f"FAIL [{tool}]: " + ", ".join(failures), flush=True)
        return 1
    if fail_on_not_run:
        print(f"FAIL [{tool}]: incomplete run", flush=True)
        return 2
    print(f"PASS [{tool}]: all comparisons byte-for-byte equal", flush=True)
    return 0


def parse_args(argv=None):
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("tool", nargs="?", default="cgen", choices=[*TOOLS.keys(), "all"], help="tool to build and verify (default: cgen)")
    ap.add_argument("--tool", dest="tool_flag", choices=[*TOOLS.keys(), "all"], help="alias for positional tool")
    ap.add_argument("--self", dest="self_source", action="store_true", help="also compare over the tool's own source")
    ap.add_argument("--ship", action="store_true", help="run stages with --ship (default: semantics build without --ship)")
    ap.add_argument("--no-run-corpus", action="store_true", help="compare emitted C without compiling/running each corpus unit")
    ap.add_argument("--loft", default=os.path.join(ROOT, "target", "release", "loft"), help="path to Rust loft binary")
    ap.add_argument("--jobs", type=int, default=max(2, min(20, os.cpu_count() or 4)), help="parallel cc workers for split units")
    ap.add_argument("--rss-cap-mib", type=float, default=0.0, help="per-stage RSS cap in MiB (0 = uncapped)")
    ap.add_argument("--timeout", type=int, default=3600, help="per-stage timeout in seconds")
    ap.add_argument("--work-dir", default="", help="directory for build artefacts (default: temporary directory)")
    ap.add_argument("--keep", action="store_true", help="keep temporary working directory")
    o = ap.parse_args(argv)
    if o.tool_flag:
        o.tool = o.tool_flag
    return o


def main(argv=None):
    args = parse_args(argv)
    env = dict(os.environ)
    scratch_tmp = os.environ.get("LOFT_TMPDIR") or os.environ.get("TMPDIR")
    if scratch_tmp:
        env["TMPDIR"] = scratch_tmp
        env["LOFT_TMPDIR"] = scratch_tmp
    try:
        suite_dir = str(suite_pin.ensure(quiet=True))
        env["LOFT_SUITE_DIR"] = suite_dir
    except SystemExit:
        suite_dir = os.environ.get("LOFT_SUITE_DIR", "")

    targets = list(TOOLS.keys()) if args.tool == "all" else [args.tool]
    rc = 0
    for t in targets:
        r = prove_tool(t, args, env, suite_dir)
        if r != 0 and rc == 0:
            rc = r
    return rc


if __name__ == "__main__":
    sys.exit(main())
