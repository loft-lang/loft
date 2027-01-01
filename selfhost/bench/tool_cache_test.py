#!/usr/bin/env python3
# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""The check tools' cache and GitHub's builds of them (`scratch.cached_tool`,
`scripts/lil_tools_fetch.py`), over small checkouts made here.

    selfhost/bench/tool_cache_test.py [-k NAME]      one to three minutes; no compiler, no network

`loft`, `gh` and the pre-release are stand-ins: the compiler writes a script that prints the
sources it read, `gh` answers from files and a server here offers what a test puts there, so a test sees which build served, how often each was asked, and what a
run says.  Every test runs `cached_tool` in processes of its own, as the scripts do.
"""
import ast
import gzip
import io
import hashlib
import http.server
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tarfile
import tempfile
import threading
import time
import unittest

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.dirname(os.path.dirname(HERE))
TOOLS = ("lil_elab", "lil_middle", "lil_vm", "cgen")
STAGES = ",".join(TOOLS[:3])

LOFT = r'''#!/usr/bin/env python3
# stamp @STAMP@
import os, sys, time
a = sys.argv[1:]
if os.environ.get("LOFT_EMIT_PARSED"):
    open(os.environ["LOFT_EMIT_PARSED"], "w", encoding="utf-8").write("@IMAGE@")
    sys.exit(0)
if a[0] == "--interpret":
    d = os.path.join(os.environ["XDG_CACHE_HOME"], "loft")
    os.makedirs(d, exist_ok=True)
    open(os.path.join(d, "program-1.manifest"), "w", encoding="utf-8").write("sig v1|1.0|head|linux|none|@STAMP@//false\n")
    sys.exit(0)
out, src, libs, ship = "", a[-1], [], "--ship" in a
for k, v in zip(a, a[1:]):
    if k == "--out": out = v
    if k == "--lib": libs.append(v)
name = os.path.basename(src)[:-5]
# The per-file build's state of the one library file, as the compiler keeps it: paths from the
# checkout's root, the source's hash in its header.  The log says whether the file was built.
import hashlib
at = os.path.dirname(os.path.abspath(src)) + "/.loft"
lib = next((p for p in (os.path.abspath(os.path.join(d, "shared.loft")) for d in libs) if os.path.isfile(p)), None)
if lib and not ship:
    files = {f"{at}/per-file/{name}/hdr/shared.hdr.keys": f"1\n@source {hashlib.sha256(open(lib, 'rb').read()).hexdigest()}\n"
                                                         "@build v1|1.0|head|linux|none|@STAMP@//false\n",
             f"{at}/per-file/{name}/units/shared-1.c": "unit",
             f"{at}/per-file/{name}/main.uses": "shared\n"}
    now = all(os.path.isfile(f) and open(f, encoding="utf-8").read() == t for f, t in files.items())
    if os.path.isfile(f"{at}/per-file/{name}/units/broken.c"): sys.exit("error: broken")
    for f, text in files.items() if not now else ():
        os.makedirs(os.path.dirname(f), exist_ok=True)
        open(f, "w", encoding="utf-8").write(text)
    # The object, named by the C it is made of; one that is taken is dated anew.
    obj = f"{at}/cache/units/unit-{hashlib.sha256(open(lib, 'rb').read()).hexdigest()[:16]}.o"
    with open(os.environ["LOG"], "a", encoding="utf-8") as fh:
        fh.write(f"object {'reused' if os.path.isfile(obj) else 'compiled'}\n")
    os.makedirs(os.path.dirname(obj), exist_ok=True)
    open(obj, "w", encoding="utf-8").write("object")
    with open(os.environ["LOG"], "a", encoding="utf-8") as fh:
        fh.write(f"file {'reused' if now else 'built'}\n")
with open(os.environ["LOG"], "a", encoding="utf-8") as fh:
    fh.write(f"build {name} {'ship' if ship else 'semantics'}\n")
text = open(src, encoding="utf-8").read()
for d in libs:
    p = os.path.join(d, "shared.loft")
    if os.path.isfile(p): text += open(p, encoding="utf-8").read()
up = os.path.dirname(os.path.realpath(__file__))
while not os.path.isdir(os.path.join(up, "default")): up = os.path.dirname(up)
std = os.path.join(up, "default", "a.loft")
text += open(std, encoding="utf-8").read()
time.sleep(float(os.environ.get("BUILD_SECONDS", "0")))
# A test that asks holds the build until it has made the file named, at most half a minute.
ends = time.monotonic() + 30
while os.environ.get("BUILD_UNTIL") and not os.path.exists(os.environ["BUILD_UNTIL"]) and time.monotonic() < ends:
    time.sleep(0.05)
exe = os.path.join(out, name)
# As a real tool, it opens a library beside itself before anything else.
open(os.path.join(out, "libcrt_shim_1.so"), "w", encoding="utf-8").write("library")
open(exe, "w", encoding="utf-8").write("#!/bin/sh\n[ -f \"$(dirname \"$0\")/libcrt_shim_1.so\" ] ||"
                     " { echo 'loft: cannot find the native library' >&2; exit 1; }\ncat <<'EOF'\n" + text + "\nEOF\n")
os.chmod(exe, 0o755)
'''

GH = r'''#!/usr/bin/env python3
import json, os, shutil, sys, time
d = os.environ["GH_DIR"]
with open(os.environ["LOG"], "a", encoding="utf-8") as fh:
    fh.write("gh " + " ".join(sys.argv[1:3]) + "\n")
say = json.load(open(os.path.join(d, "say.json"), encoding="utf-8"))
time.sleep(say.get("sleep", 0))
if say.get("fail"):
    sys.exit(say["fail"])
if sys.argv[1] == "api":
    path = sys.argv[2]
    if "/runs?" in path:
        print(json.dumps({"workflow_runs": say["runs"] if "event=push" in path else []}))
    else:
        name = path.split("name=")[1]
        print(json.dumps({"artifacts": [a for a in say["artifacts"] if a["name"] == name]}))
else:
    run, name, dest = sys.argv[3], sys.argv[7], sys.argv[9]
    shutil.copytree(os.path.join(d, run, name), dest, dirs_exist_ok=True)
'''

RUN = r'''
import concurrent.futures as cf, json, os, sys
root = sys.argv[1]
sys.path.insert(0, os.path.join(root, "selfhost", "bench"))
import scratch
f = scratch._fetcher(root)
f.OFFERS = os.environ["OFFERS"] + "/tools"
f.OFFER_LIST = os.environ["OFFERS"] + "/list"
if os.environ.get("MACHINE"):
    f.platform.machine = lambda: os.environ["MACHINE"]
if os.environ.get("LOOKUP"):
    look = f.look
    f.LOOKUP_SECONDS = float(os.environ["LOOKUP"])
    f.look = lambda r, l: look(r, l, f.LOOKUP_SECONDS)
loft = os.path.join(root, "target", "release", "loft")
if os.environ.get("ALLOW"):
    f._loads = lambda exe: True
    scratch.allow_offered_loft()
def one(n):
    src, env, opts = scratch.tool_spec(root, n, dict(os.environ))
    return n, scratch.cached_tool(root, loft, src, env, **opts)
names = sys.argv[2].split(",")
with scratch.tools_in_use(), cf.ThreadPoolExecutor(len(names)) as ex:
    got = dict(ex.map(one, names))
print(json.dumps(got), flush=True)
print("offered loft:", scratch.offered_loft_used(), file=sys.stderr)
if os.environ.get("HOLD"):
    sys.stdin.read()
'''


# A tool as GitHub builds it: it opens a library beside itself before anything else.
NEEDS_ITS_LIBRARY = b"""#!/bin/sh
[ -f "$(dirname "$0")/libcrt_shim_1.so" ] || exit 1
"""


def write(path, text, mode=0o644):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8") as fh:
        fh.write(text)
    os.chmod(path, mode)


def read(path):
    with open(path, encoding="utf-8") as fh:
        return fh.read()


class Offers(http.server.ThreadingHTTPServer):
    """The pre-release: `files` by name, `listed` the sha256 GitHub tells, `asked` every request."""

    def __init__(self):
        self.files, self.listed, self.asked, self.wait = {}, None, [], 0
        self.status, self.fails = None, None
        super().__init__(("127.0.0.1", 0), self.Answer)
        threading.Thread(target=self.serve_forever, daemon=True).start()

    def handle_error(self, request, client_address):
        pass

    class Answer(http.server.BaseHTTPRequestHandler):
        def do_GET(self):
            srv, name = self.server, self.path.rsplit("/", 1)[1]
            srv.asked.append(name)
            time.sleep(srv.wait)
            body = srv.files.get(name)
            if name == "list" and srv.listed is not None:
                body = json.dumps({"assets": [{"name": n, "digest": d} for n, d in srv.listed.items()]}).encode()
            self.send_response(srv.status or (503 if name == srv.fails else 200 if body is not None else 404))
            self.end_headers()
            if self.command == "GET":
                self.wfile.write(body or b"")

        do_HEAD = do_GET

        def log_message(self, *args):
            pass


class Case(unittest.TestCase):
    def setUp(self):
        self.offers = Offers()
        self.addCleanup(self.offers.server_close)
        self.addCleanup(self.offers.shutdown)
        self.tmp = os.path.realpath(tempfile.mkdtemp(prefix="tool-cache-test-"))
        self.addCleanup(shutil.rmtree, self.tmp, True)
        self.log = os.path.join(self.tmp, "log")
        self.gh = os.path.join(self.tmp, "gh")
        write(os.path.join(self.tmp, "bin", "gh"), GH, 0o755)
        write(self.log, "")
        self.env = {"PATH": os.path.join(self.tmp, "bin") + ":" + os.environ["PATH"], "HOME": self.tmp,
                    "XDG_CACHE_HOME": os.path.join(self.tmp, "cache"), "LOG": self.log, "GH_DIR": self.gh,
                    "TMPDIR": self.tmp, "OFFERS": f"http://127.0.0.1:{self.offers.server_port}", "GIT_CONFIG_GLOBAL": "/dev/null"}
        self.keep = os.path.join(self.tmp, "cache", "loft-tools")
        self.a = self.checkout("a")
        self.say()

    def git(self, root, *args):
        return subprocess.run(["git", "-C", root, "-c", "user.name=t", "-c", "user.email=t@t", *args],
                              check=True, capture_output=True, text=True, env=self.env).stdout.strip()

    def checkout(self, name):
        r = os.path.join(self.tmp, name)
        for f in ("selfhost/bench/scratch.py", "selfhost/bench/tool_state.py", "selfhost/bench/offered_loft.py",
                  "selfhost/bench/tool_tests.py", "scripts/lil_tools_fetch.py",
                  "scripts/lil_tools_publish.py", *(f"tools/{t}/{f}" for t in TOOLS for f in ("loft.toml", "scripts.toml"))):
            write(os.path.join(r, f), read(os.path.join(ROOT, f)))
        for f, text in (("default/a.loft", "// std\n"), ("src/x.rs", "// rust\n"), ("src/c/rt.h", "// c\n"),
                        ("loft-ffi/src/lib.rs", ""), ("Cargo.toml", ""), ("Cargo.lock", ""),
                        ("selfhost/loft.toml", ""), ("selfhost/crt/loft.toml", ""),
                        ("selfhost/crt/src/crt.loft", "// crt\n"), ("selfhost/crt/tests/t.loft", "// test\n"),
                        ("selfhost/src/shared.loft", "// shared\n"),
                        (".gitignore", "target\n__pycache__\nnative-auto\n")):
            write(os.path.join(r, f), text)
        for t in TOOLS:
            d = "front" if t == "cgen" else "bench"
            write(os.path.join(r, "selfhost", d, f"{t}.loft"), f"use shared;\n// {t}\n")
        self.git(self.tmp, "init", "-q", r)
        self.compiler(r)
        self.commit(r)
        return r

    def commit(self, root):
        self.git(root, "add", "-A")
        self.git(root, "commit", "-qm", "x", "--allow-empty")
        return self.git(root, "rev-parse", "HEAD")

    def compiler(self, root, image="image"):
        """The stand-in compiler, built from the sources of `root` as they are."""
        sys.path.insert(0, HERE)
        import scratch
        write(os.path.join(root, "target", "release", "loft"),
              LOFT.replace("@STAMP@", scratch.source_stamp(root)).replace("@IMAGE@", image), 0o755)

    def say(self, runs=(), **more):
        """What `gh` answers.  A run: `(id, sha, event, repository, status, artifacts)`."""
        rows, arts = [], []
        for i, (rid, sha, event, repo, status, names) in enumerate(runs):
            rows.append({"id": rid, "head_sha": sha, "event": event, "status": status,
                         "head_repository": {"full_name": repo}, "created_at": f"2026-01-{28 - i}"})
            for n in names:
                arts.append({"name": n, "expired": False, "workflow_run": {"id": rid}})
                t = n.removeprefix("lil-bin-")
                at = os.path.join(self.gh, str(rid), n, *(["stages", t] if t in TOOLS[:3] else []))
                os.makedirs(at, exist_ok=True)
                write(os.path.join(at, t), NEEDS_ITS_LIBRARY.decode(), 0o755)
                write(os.path.join(at, "libcrt_shim_1.so"), "library")
        write(os.path.join(self.gh, "say.json"), json.dumps({"runs": rows, "artifacts": arts, **more}))

    def fits(self, event="push", repo="loft-lang/loft", status="completed", names=tuple(f"lil-bin-{t}" for t in TOOLS)):
        """GitHub holds a build of the checkout's commit."""
        self.say([(7, self.git(self.a, "rev-parse", "HEAD"), event, repo, status, names)])

    def start(self, root=None, names="lil_elab", **env):
        return subprocess.Popen([sys.executable, "-c", RUN, root or self.a, names], env={**self.env, **env},
                                stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)

    def run_(self, root=None, names="lil_elab", **env):
        p = self.start(root, names, **env)
        out, err = p.communicate(timeout=60)
        self.assertEqual(p.returncode, 0, err)
        return json.loads(out), err

    def logged(self, what):
        return [l for l in read(self.log).splitlines() if l.startswith(what)]

    def wait_for_build(self):
        ends = time.monotonic() + 30
        while not self.logged("build") and time.monotonic() < ends:
            time.sleep(0.05)
        self.assertTrue(self.logged("build"), "no build began")

    def built_here(self, said, **env):
        """The run falls back to one local build, and says why."""
        _, err = self.run_(**env)
        self.assertEqual(len(self.logged("build")), 1, err)
        self.assertIn(said, err)
        self.assertIn("lil_elab built here", err)

    def offer(self, name="lil_elab", ship=False, body=NEEDS_ITS_LIBRARY, whole=None, library=True):
        """The pre-release offers the tool `name` as this checkout asks for it."""
        p = subprocess.run([sys.executable, "-c", "import sys; sys.path.insert(0, sys.argv[1] + '/selfhost/bench')\n"
                            "import scratch\nfor e, _ in scratch.local_builds(sys.argv[1], sys.argv[1] + "
                            "'/target/release/loft', sys.argv[2]): print(e)", self.a, name],
                           env=self.env, check=True, capture_output=True, text=True)
        entry = p.stdout.split()[ship]
        out = io.BytesIO()
        with tarfile.open(fileobj=out, mode="w:gz") as tar:
            for n, data in ((name, body), *([("libcrt_shim_1.so", b"library")] if library else [])):
                info = tarfile.TarInfo(n)
                info.size = len(data)
                tar.addfile(info, io.BytesIO(data))
        packed = out.getvalue()[:whole]
        self.offers.files[f"{entry}-linux-x86_64.tar.gz"] = packed
        self.offers.listed = {f"{entry}-linux-x86_64.tar.gz": "sha256:" + hashlib.sha256(packed).hexdigest()}
        return entry


class GitHub(Case):
    def test_a_fitting_build_is_fetched_once_and_then_ready(self):
        self.fits()
        got, err = self.run_(names=STAGES + ",cgen")
        self.assertEqual(self.logged("build"), [], err)
        sha = self.git(self.a, "rev-parse", "HEAD")[:10]
        self.assertIn(f"check tools: cgen, lil_elab, lil_middle, lil_vm fetched, built on GitHub from {sha}", err)
        self.assertEqual(len(self.logged("gh run")), 4, "one download a tool")
        self.assertEqual(len(self.logged("gh api")), 6, "one lookup serves the four tools")
        again, err = self.run_(names=STAGES + ",cgen")
        self.assertEqual(again, got)
        self.assertIn("cgen, lil_elab, lil_middle, lil_vm ready here", err)
        self.assertEqual(len(self.logged("gh api")), 6, "nothing is asked for a tool in the cache")

    def test_a_pull_requests_build_is_never_taken(self):
        self.fits(event="pull_request")
        self.built_here("GitHub keeps no build of it")

    def test_another_repositorys_build_is_never_taken(self):
        self.fits(repo="someone/loft")
        self.built_here("GitHub keeps no build of it")

    def test_a_source_that_differs_refuses(self):
        for path in ("selfhost/src/shared.loft", "selfhost/crt/src/crt.loft", "selfhost/loft.toml"):
            with self.subTest(path):
                self.fits()
                write(self.log, "")
                write(os.path.join(self.a, path), f"// edited {path}\n")
                self.built_here(path)
                self.commit(self.a)

    def test_a_compiler_built_from_other_sources_refuses(self):
        self.fits()
        write(os.path.join(self.a, "src", "x.rs"), "// edited\n")
        self.compiler(self.a)
        self.built_here("src/x.rs")

    def test_a_compiler_that_is_not_the_checkouts_refuses(self):
        self.fits()
        path = os.path.join(self.a, "target", "release", "loft")
        write(path, read(path).replace("|none|", "|none|0"), 0o755)
        self.built_here("was built from other sources")

    def test_a_file_only_the_commit_has_refuses(self):
        other = os.path.join(self.a, "selfhost", "crt", "src", "more.h")
        write(other, "// more\n")
        self.commit(self.a)
        self.fits()
        os.unlink(other)
        self.built_here("selfhost/crt/src/more.h")

    def test_a_switch_that_changes_the_build_refuses(self):
        self.fits()
        self.built_here("LOFT_NO_PARK is set", LOFT_NO_PARK="1")

    def test_a_manifest_that_names_other_inputs_refuses(self):
        self.fits()
        write(os.path.join(self.gh, "7", "lil-bin-lil_elab", "stages", "lil_elab", "manifest.json"),
              json.dumps({"tool": "lil_elab", "inputs": {"options": {}}}))
        self.built_here("names other inputs than its commit")

    def test_a_build_that_does_not_load_refuses(self):
        self.fits()
        write(os.path.join(self.gh, "7", "lil-bin-lil_elab", "stages", "lil_elab", "lil_elab"), "no program", 0o755)
        self.built_here("does not start on this system")

    def test_a_build_still_running_is_named_and_not_waited_for(self):
        self.fits(status="in_progress", names=())
        self.built_here("GitHub is still building")

    def test_without_gh(self):
        bare = os.path.join(self.tmp, "bare")
        os.makedirs(bare)
        for tool in ("git", "python3", "cc", "sh", "cat", "ldd"):
            if shutil.which(tool):
                os.symlink(shutil.which(tool), os.path.join(bare, tool))
        self.built_here("gh is not installed", PATH=bare)

    def test_gh_that_refuses_is_quoted(self):
        self.say(fail="To get started with GitHub CLI, please run:  gh auth login")
        self.built_here("gh: To get started with GitHub CLI")

    def test_a_slow_github_is_left_after_the_bound(self):
        self.say(sleep=40)
        t = time.monotonic()
        self.built_here("did not answer", LOOKUP="1")
        self.assertLess(time.monotonic() - t, 25)

    def test_the_override_asks_nothing_and_takes_nothing_fetched(self):
        self.fits()
        fetched, _ = self.run_()
        write(self.log, "")
        got, err = self.run_(LOFT_LIL_TOOLS="local")
        self.assertEqual(self.logged("gh"), [])
        self.assertEqual(len(self.logged("build")), 1)
        self.assertNotEqual(got, fetched)
        self.assertIn("lil_elab built here", err)

    def test_a_misspelt_override_is_refused(self):
        p = self.start(LOFT_LIL_TOOLS="locla")
        self.assertIn("`github` (the default) or `local`", p.communicate(timeout=60)[1])
        self.assertNotEqual(p.returncode, 0)

    def test_ci_builds_its_own(self):
        self.fits()
        got, _ = self.run_(CI="true")
        self.assertEqual(self.logged("gh"), [])
        self.assertEqual(len(self.logged("build")), 1)
        self.assertTrue(got["lil_elab"].startswith(os.path.join(self.a, "target")), got)

    def test_the_shipped_generator_serves_a_run_that_asks_no_tier(self):
        self.fits()
        got, _ = self.run_(names="cgen")
        self.assertEqual(self.logged("build"), [])
        manifest = json.loads(read(os.path.join(os.path.dirname(got["cgen"]), "manifest.json")))
        self.assertIs(manifest["inputs"]["options"]["ship"], True)
        self.assertIn("built by", manifest["inputs"])
        own, _ = self.run_(names="cgen", LOFT_CGEN_TOOL_BUILD="semantics")
        self.assertEqual(self.logged("build"), ["build cgen semantics"])
        self.assertNotEqual(own, got)


class PreRelease(Case):
    def test_an_offered_build_is_taken_without_gh(self):
        self.offer()
        got, err = self.run_()
        self.assertEqual(self.logged(""), [], err)
        self.assertIn("lil_elab fetched from GitHub's tools pre-release", err)
        self.offers.asked.clear()
        again, err = self.run_()
        self.assertEqual(again, got)
        self.assertIn("lil_elab ready here", err)
        self.assertEqual(self.offers.asked, [])

    def test_what_is_not_offered_comes_from_the_workflow(self):
        self.fits()
        self.offer()
        _, err = self.run_(names="lil_elab,lil_vm")
        self.assertEqual(self.logged("build"), [], err)
        self.assertIn("lil_elab fetched from GitHub's tools pre-release", err)
        self.assertIn("lil_vm fetched, built on GitHub from", err)

    def test_the_tier_asked_for_first_and_then_the_other(self):
        self.offer("cgen", ship=True)
        ship, _ = self.run_(names="cgen")
        self.assertEqual(self.logged("build"), [])
        self.assertIs(self.manifest(ship)["inputs"]["options"]["ship"], True)
        shutil.rmtree(os.path.dirname(ship["cgen"]))
        self.offer("cgen")
        got, _ = self.run_(names="cgen")
        self.assertIs(self.manifest(got)["inputs"]["options"]["ship"], False)

    def manifest(self, got):
        return json.loads(read(os.path.join(os.path.dirname(got["cgen"]), "manifest.json")))

    def test_an_edited_source_asks_for_another_build(self):
        self.offer()
        write(os.path.join(self.a, "selfhost", "src", "shared.loft"), "// edited\n")
        self.built_here("GitHub keeps no build of it")

    def test_a_file_that_is_cut_short_refuses(self):
        self.offer(whole=60)
        self.built_here("did not arrive whole")

    def test_a_file_github_lists_otherwise_refuses(self):
        self.offer()
        self.offers.listed = dict.fromkeys(self.offers.listed, "sha256:00")
        self.built_here("is not the file GitHub lists")

    def test_without_the_list_the_file_still_serves(self):
        self.offer()
        self.offers.listed = None
        self.run_()
        self.assertEqual(self.logged("build"), [])

    def test_a_tool_without_the_library_it_opens_refuses(self):
        self.offer(library=False)
        self.built_here("does not start on this system")

    def test_a_program_offered_alone_is_not_taken(self):
        entry = self.offer()
        self.offers.files = {f"{entry}-linux-x86_64.gz": gzip.compress(NEEDS_ITS_LIBRARY)}
        self.built_here("GitHub keeps no build of it")
        self.assertNotIn(f"{entry}-linux-x86_64.gz", self.offers.asked)

    def test_the_fetched_tool_starts_with_its_library_beside_it(self):
        self.offer()
        exe = self.run_()[0]["lil_elab"]
        self.assertEqual(self.logged("build"), [])
        self.assertIn("libcrt_shim_1.so", os.listdir(os.path.dirname(exe)))
        self.assertEqual(subprocess.run([exe], cwd=self.tmp, env={}).returncode, 0)

    def test_a_file_that_does_not_start_refuses(self):
        self.offer(body=b"no program")
        self.built_here("does not start on this system")

    def test_another_machine_does_not_ask(self):
        self.offer()
        self.built_here("GitHub keeps no build of it", MACHINE="aarch64")
        self.assertEqual(self.offers.asked, [])

    def test_offline_asks_nothing_more(self):
        self.fits()
        self.built_here("GitHub is not reached", OFFERS="http://127.0.0.1:9")
        self.assertEqual(self.logged("gh"), [])

    def test_no_answer_is_left_after_the_bound(self):
        self.offers.wait = 20
        t = time.monotonic()
        self.built_here("GitHub did not answer within", LOOKUP="1")
        self.assertLess(time.monotonic() - t, 15)
        self.assertEqual(self.logged("gh"), [])

    def test_the_override_and_ci_do_not_ask(self):
        self.offer()
        for k, v in (("LOFT_LIL_TOOLS", "local"), ("CI", "true")):
            write(self.log, "")
            self.run_(**{k: v})
            self.assertEqual(self.logged("build"), ["build lil_elab semantics"])
            shutil.rmtree(os.path.join(self.a, "target", "selfhost-tools"))
        self.assertEqual(self.offers.asked, [])


class Loft(Case):
    """`lil_tools_fetch.py loft`."""

    def setUp(self):
        super().setUp()
        self.loft = os.path.join(self.a, "target", "release", "loft")
        with open(self.loft, "rb") as fh:
            self.own = fh.read()
        sys.path.insert(0, HERE)
        import scratch
        self.asset = f"loft-{scratch.source_stamp(self.a)}-linux-x86_64.gz"
        self.offers.files[self.asset] = gzip.compress(self.own)

    def ask(self, **env):
        code = ("import os, sys; sys.path.insert(0, sys.argv[1] + '/scripts')\nimport lil_tools_fetch as f\n"
                "f.OFFERS = os.environ['OFFERS'] + '/tools'; f.OFFER_LIST = os.environ['OFFERS'] + '/list'\n"
                "f.DAILY = os.environ['OFFERS'] + '/daily'; f.DAILY_WAITS = (0,)\n"
                "f._loads = lambda exe: True\nsys.argv[1:] = ['loft']\nsys.exit(f.main())")
        p = subprocess.run([sys.executable, "-c", code, self.a], env={**self.env, **env}, capture_output=True, text=True)
        return p.returncode, p.stdout + p.stderr

    def test_a_missing_one_is_fetched(self):
        os.unlink(self.loft)
        self.assertEqual(self.ask()[0], 0)
        with open(self.loft, "rb") as fh:
            self.assertEqual(fh.read(), self.own)
        self.assertTrue(os.access(self.loft, os.X_OK))
        self.assertEqual(os.listdir(os.path.dirname(self.loft)), ["loft"])

    def test_a_stale_one_is_replaced_and_its_other_names_are_not(self):
        os.unlink(self.loft)
        write(self.loft, LOFT.replace("@STAMP@", "0" * 16), 0o755)
        other = os.path.join(self.a, "target", "deps-loft")
        os.link(self.loft, other)
        self.assertEqual(self.ask()[0], 0)
        with open(self.loft, "rb") as fh:
            self.assertEqual(fh.read(), self.own)
        self.assertIn("0" * 16, read(other))

    def test_the_trees_own_is_left(self):
        write(self.loft, self.own.decode() + "# mine\n", 0o755)
        code, said = self.ask()
        self.assertEqual((code, self.offers.asked), (0, []), said)
        self.assertIn("# mine", read(self.loft))

    def test_one_that_does_not_fit_is_refused(self):
        self.offers.files[self.asset] = gzip.compress(LOFT.replace("@STAMP@", "0" * 16).encode())
        os.unlink(self.loft)
        code, said = self.ask()
        self.assertEqual(code, 3)
        self.assertIn("does not fit", said)
        self.assertEqual(os.listdir(os.path.dirname(self.loft)), [])

    def test_none_offered_says_to_build(self):
        write(os.path.join(self.a, "src", "x.rs"), "// edited\n")
        code, said = self.ask()
        self.assertEqual(code, 3)
        self.assertIn("GitHub offers none for these sources", said)
        self.assertIn("cargo build --release --bin loft", said)

    RUNTIME = "loft-runtime-x86_64-unknown-linux-gnu.tar.gz"

    def runtime(self):
        """The archive a build of main holds this loft in; the `tools` pre-release offers it no more."""
        import io
        import tarfile
        self.offers.files.pop(self.asset)
        held = io.BytesIO()
        with tarfile.open(fileobj=held, mode="w:gz") as tar:
            info = tarfile.TarInfo("loft-runtime-x86_64-unknown-linux-gnu/bin/loft")
            info.size = len(self.own)
            tar.addfile(info, io.BytesIO(self.own))
        return held.getvalue()

    def daily(self, stamp, broken=b""):
        """Offer this loft as main's daily build alone, made from the sources of `stamp`."""
        import hashlib
        held = self.runtime()
        self.offers.files[self.RUNTIME] = held + broken
        self.offers.files["loft-x86_64-unknown-linux-gnu.txt"] = (
            f"commit: 1\nsources: {stamp}\nsha256: {hashlib.sha256(held).hexdigest()}  {self.RUNTIME}\n").encode()

    def run_of_main(self):
        """Offer this loft as an artifact of the run of a commit of main that `daily` does not hold."""
        self.say([(7, self.git(self.a, "rev-parse", "HEAD"), "push", "loft-lang/loft", "completed", [])])
        at = os.path.join(self.gh, "7", "loft-daily-runtime-x86_64-unknown-linux-gnu")
        os.makedirs(at)
        with open(os.path.join(at, self.RUNTIME), "wb") as fh:
            fh.write(self.runtime())

    def test_a_later_merge_of_the_day_is_taken_from_its_run(self):
        os.unlink(self.loft)
        self.run_of_main()
        code, said = self.ask()
        self.assertEqual(code, 0, said)
        self.assertIn("build of a commit of main", said)
        with open(self.loft, "rb") as fh:
            self.assertEqual(fh.read(), self.own)

    def test_a_run_of_other_sources_is_not_taken(self):
        self.run_of_main()
        write(os.path.join(self.a, "src", "x.rs"), "// edited\n")
        code, said = self.ask()
        self.assertEqual(code, 3)
        self.assertIn("GitHub offers none for these sources", said)
        self.assertEqual(self.logged("gh run"), [])

    def test_main_takes_its_daily_build(self):
        os.unlink(self.loft)
        self.daily(self.asset.split("-")[1])
        code, said = self.ask()
        self.assertEqual(code, 0, said)
        self.assertIn("daily build of main", said)
        with open(self.loft, "rb") as fh:
            self.assertEqual(fh.read(), self.own)
        self.assertEqual(os.listdir(os.path.dirname(self.loft)), ["loft"])

    def test_the_daily_build_of_other_sources_is_not_taken(self):
        os.unlink(self.loft)
        self.daily("0" * 16)
        code, said = self.ask()
        self.assertEqual(code, 3)
        self.assertIn("GitHub offers none for these sources", said)

    def test_a_daily_build_that_is_being_replaced_is_refused(self):
        os.unlink(self.loft)
        self.daily(self.asset.split("-")[1], broken=b"more")
        code, said = self.ask()
        self.assertEqual(code, 3)
        self.assertIn("ask again in a minute", said)
        self.assertEqual(os.listdir(os.path.dirname(self.loft)), [])

    def test_the_override_fetches_none(self):
        os.unlink(self.loft)
        code, said = self.ask(LOFT_LIL_TOOLS="local")
        self.assertEqual((code, self.offers.asked), (3, []), said)

    def test_a_check_without_loft_names_the_command(self):
        os.unlink(self.loft)
        p = self.start()
        said = p.communicate(timeout=60)[1]
        self.assertIn("scripts/lil_tools_fetch.py loft", said)
        self.assertNotIn("Traceback", said)
        self.assertNotEqual(p.returncode, 0)


class State(Case):
    """The per-file state GitHub offers, taken for a build here."""

    def setUp(self):
        super().setUp()
        sys.path.insert(0, HERE)
        import scratch
        import tool_state
        self.state, self.stamp = tool_state, scratch.source_stamp(self.a)
        self.source = "selfhost/bench/lil_elab.loft"
        self.asset = f"state-lil_elab-{self.stamp}-linux-x86_64.tar.gz"
        self.run_(LOFT_LIL_TOOLS="local")
        self.assertEqual(self.logged("file"), ["file built"])
        self.b = self.checkout("deeper/b")
        self.offer()
        shutil.rmtree(self.a)
        write(self.log, "")

    def offer(self):
        self.packed = os.path.join(self.tmp, "packed")
        self.state.pack(self.a, self.source, self.packed)
        with open(self.packed, "rb") as fh:
            self.offers.files[self.asset] = fh.read()

    def shared(self, text):
        write(os.path.join(self.b, "selfhost", "src", "shared.loft"), text)

    def test_another_checkout_builds_only_what_was_edited(self):
        _, err = self.run_(self.b)
        self.assertEqual(self.logged("file"), ["file reused"], err)
        self.assertIn("lil_elab is built from GitHub's per-file state", err)
        self.assertEqual(sorted(os.listdir(self.b + "/selfhost/bench/.loft/per-file")), ["lil_elab", "lil_elab.lock"])
        self.shared("// sHared\n")
        self.run_(self.b)
        self.assertEqual(self.logged("file"), ["file reused", "file built"])

    def test_the_checkouts_own_state_is_left(self):
        self.run_(self.b, LOFT_LIL_TOOLS="local")
        self.shared("// another\n")
        self.offers.asked.clear()
        self.run_(self.b)
        self.assertEqual(self.logged("file"), ["file built"] * 2)
        self.assertNotIn(self.asset, self.offers.asked)
        with self.assertRaisesRegex(self.state.Unfit, "a state of its own"):
            self.state.place(self.b, self.source, self.packed, self.stamp)

    def test_the_state_of_another_loft_is_refused(self):
        with self.assertRaisesRegex(self.state.Unfit, "made by the loft of"):
            self.state.place(self.b, self.source, self.packed, "0" * 16)
        self.assertIsNone(self.state.stamp_of(self.b, self.source))

    def test_the_state_of_another_loft_here_is_replaced(self):
        keys = self.b + "/selfhost/bench/.loft/per-file/lil_elab/hdr/old.hdr.keys"
        write(keys, "1\n@build v1|1.0|head|linux|none|" + "0" * 16 + "//false\n")
        write(self.b + "/selfhost/bench/.loft/per-file/lil_elab/main.uses", "")
        self.run_(self.b)
        self.assertEqual(self.logged("file"), ["file reused"])
        self.assertFalse(os.path.exists(keys))

    def test_a_state_that_is_cut_short_is_refused_and_the_tool_built(self):
        self.offers.files[self.asset] = self.offers.files[self.asset][:200]
        _, err = self.run_(self.b)
        self.assertEqual(self.logged("file"), ["file built"])
        self.assertIn("per-file state does not serve", err)

    def test_a_build_the_state_breaks_is_made_whole(self):
        self.a = self.b
        self.run_(self.b, LOFT_LIL_TOOLS="local")
        write(self.b + "/selfhost/bench/.loft/per-file/lil_elab/units/broken.c", "")
        self.offer()
        shutil.rmtree(self.b + "/selfhost/bench/.loft")
        self.shared("// edited\n")
        write(self.log, "")
        got, err = self.run_(self.b)
        self.assertIn("did not build from GitHub's per-file state", err)
        self.assertEqual(self.logged("file"), ["file built"])
        self.assertIn("// edited", read(got["lil_elab"]))

    def test_none_offered_builds_whole(self):
        self.offers.files.clear()
        self.run_(self.b)
        self.assertEqual(self.logged("file"), ["file built"])

    def test_the_override_and_ci_take_none(self):
        for k, v in (("LOFT_LIL_TOOLS", "local"), ("CI", "true")):
            write(self.log, "")
            self.run_(self.b, **{k: v})
            self.assertEqual(self.logged("file"), ["file built"])
            shutil.rmtree(self.b + "/selfhost/bench/.loft")
            shutil.rmtree(self.b + "/target/selfhost-tools")
        self.assertEqual(self.offers.asked, [])

    def test_the_compiler_sees_no_variable_that_cannot_change_a_build(self):
        code = ("import sys; sys.path.insert(0, sys.argv[1] + '/selfhost/bench')\nimport scratch\n"
                "e = {'LOFT_LIL_BUILD_JOBS': '1', 'LOFT_KEEP_TMP': '1', 'LOFT_C_UNITS_JOBS': '16'}\n"
                "a, b = (scratch._build_env(sys.argv[1], 'loft', x) for x in ({}, e))\nprint(a == b)")
        p = subprocess.run([sys.executable, "-c", code, self.b], env=self.env, capture_output=True, text=True)
        self.assertEqual(p.stdout.strip(), "True", p.stderr)


class OfferedLoft(Case):
    """In a checkout whose compiler was edited, the loft offered for the `integration` commit it
    holds builds the check tools (`offered_loft.py`)."""

    def setUp(self):
        super().setUp()
        sys.path.insert(0, HERE)
        import scratch
        self.base = self.git(self.a, "rev-parse", "HEAD")
        self.git(self.a, "update-ref", "refs/remotes/origin/integration-ready", self.base)
        with open(os.path.join(self.a, "target", "release", "loft"), "rb") as fh:
            self.offers.files[f"loft-{scratch.source_stamp(self.a)}-linux-x86_64.gz"] = gzip.compress(fh.read())
        self.offer()
        self.edit("src/x.rs", "// edited\n")

    def edit(self, path, text, **kw):
        write(os.path.join(self.a, path), text)
        self.compiler(self.a, **kw)

    def refused(self, why, **env):
        _, err = self.run_(ALLOW="1", **env)
        self.assertIn("offered loft: None", err)
        self.assertIn(why, err)
        self.assertEqual(len(self.logged("build")), 1, err)
        self.assertIn("lil_elab built here", err)
        self.assertNotIn("by the loft of", err)

    def test_an_edit_of_rust_alone_builds_nothing(self):
        for _ in range(2):
            _, err = self.run_(ALLOW="1")
            self.assertEqual(self.logged("build"), [], err)
            self.assertIn(f"by the loft of {self.base[:10]}", err)
            self.assertRegex(err, rf"offered loft: \(\['lil_elab'\], '.*', '{self.base}'\)")

    def test_the_rust_beside_the_c_runtime_is_no_part_of_it(self):
        self.edit("src/c/body.rs", "// edited\n")
        self.assertIn(self.base, self.run_(ALLOW="1")[1])
        self.assertEqual(self.logged("build"), [])

    def test_an_edited_tool_is_built_by_it_with_the_edit(self):
        write(os.path.join(self.a, "selfhost", "src", "shared.loft"), "// mine\n")
        got, err = self.run_(ALLOW="1")
        self.assertEqual(len(self.logged("build")), 1, err)
        self.assertIn("// mine", read(got["lil_elab"]))
        self.assertIn(f"lil_elab built here, by the loft of {self.base[:10]}", err)

    def test_a_tool_the_offered_loft_does_not_build_is_built_by_ones_own(self):
        broken = read(os.path.join(self.a, "target", "release", "loft")).replace(
            "out, src, libs", 'sys.exit("error: new syntax")\nout, src, libs')
        for name, data in self.offers.files.items():
            if name.startswith("loft-"):
                stamp = name[5:21]
                self.offers.files[name] = gzip.compress(re.sub(r"[0-9a-f]{16}", stamp, broken).encode())
        write(os.path.join(self.a, "selfhost", "src", "shared.loft"), "// mine\n")
        _, err = self.run_(ALLOW="1")
        self.assertIn("does not build with the loft of", err)
        self.assertIn("error: new syntax", err)
        self.assertIn("offered loft: None", err)

    def test_a_tool_of_ones_own_that_is_ready_is_used(self):
        self.run_()
        _, err = self.run_(ALLOW="1")
        self.assertIn("offered loft: None", err)

    def test_what_every_tool_is_made_of_refuses(self):
        for path in ("default/a.loft", "src/c/rt.h", "Cargo.toml", "src/c/new.h"):
            with self.subTest(path):
                write(self.log, "")
                shutil.rmtree(self.a + "/target/selfhost-tools", ignore_errors=True)
                old = read(os.path.join(self.a, path)) if os.path.exists(os.path.join(self.a, path)) else None
                self.edit(path, "// edited\n" if path != "Cargo.toml" else "# edited\n")
                self.refused(f"differ in what every tool is made of (1): {path}")
                if old is None:
                    os.unlink(os.path.join(self.a, path))
                else:
                    write(os.path.join(self.a, path), old)

    def test_another_image_of_the_standard_library_refuses(self):
        self.edit("src/x.rs", "// image\n", image="another")
        self.refused("your loft writes another image of the standard library")

    def test_a_loft_that_is_not_the_checkouts_refuses(self):
        write(os.path.join(self.a, "src", "x.rs"), "// edited again\n")
        self.refused("was built from other sources than this tree's")

    def test_a_branch_without_integration_refuses(self):
        self.git(self.a, "update-ref", "-d", "refs/remotes/origin/integration-ready")
        self.refused("the branch holds no commit of origin/integration-ready")

    def test_a_loft_no_longer_offered_refuses(self):
        self.offers.files = {n: f for n, f in self.offers.files.items() if not n.startswith("loft-")}
        self.refused("GitHub does not offer the loft of")

    def test_fetching_ahead_takes_them_too(self):
        code = ("import os, sys; sys.path.insert(0, sys.argv[1] + '/scripts')\nimport lil_tools_fetch as f\n"
                "f.OFFERS = os.environ['OFFERS'] + '/tools'; f.OFFER_LIST = os.environ['OFFERS'] + '/list'\n"
                "f._loads = lambda exe: True\nsys.argv[1:] = sys.argv[2:]\nsys.exit(f.main())")
        said = subprocess.run([sys.executable, "-c", code, self.a], env=self.env, capture_output=True, text=True).stdout
        self.assertRegex(said, rf"lil_elab: fetched from GitHub's tools pre-release: ")
        self.assertIn("lil_vm: must be built here", said)
        self.assertEqual(self.logged("build"), [])

    def test_a_script_that_does_not_ask_the_override_and_ci_never_take_it(self):
        for env in ({}, {"ALLOW": "1", "LOFT_LIL_TOOLS": "local"}, {"ALLOW": "1", "CI": "true"}):
            with self.subTest(env):
                write(self.log, "")
                shutil.rmtree(self.a + "/target/selfhost-tools", ignore_errors=True)
                _, err = self.run_(**env)
                self.assertEqual(len(self.logged("build")), 1, err)
                self.assertIn("offered loft: None", err)


class Objects(Case):
    """The objects each build in the workflow starts with, and those it hands on."""

    def build(self, tool, root):
        code = ("import os, sys; sys.path.insert(0, sys.argv[1] + '/scripts')\nimport lil_tools_fetch as f\n"
                "f.OFFERS = os.environ['OFFERS'] + '/tools'; f.OFFER_LIST = os.environ['OFFERS'] + '/list'\n"
                "import lil_tools_publish as p\np.ENV['LOG'] = os.environ['LOG']\np.build(sys.argv[2], sys.argv[1] + '/target/release/loft')")
        write(self.log, "")
        p = subprocess.run([sys.executable, "-c", code, root, tool], env={**self.env, "CI": "true"},
                           capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stderr)
        self.assertEqual(len(self.logged("build")), 1, p.stdout)
        return p.stdout

    def kept(self, tool, root):
        path = os.path.join(root, "target", "tool-state", f"objects-{tool}-linux-x86_64.tar.gz")
        if os.path.exists(path):
            with open(path, "rb") as fh:
                self.offers.files[os.path.basename(path)] = fh.read()
            with tarfile.open(path) as tar:
                return tar.getnames()
        return None

    def test_another_tools_build_and_the_next_compile_nothing_again(self):
        said = self.build("lil_vm", self.a)
        self.assertEqual(self.logged("object"), ["object compiled"])
        self.assertIn("no objects of lil_vm are offered", said)
        first = self.kept("lil_vm", self.a)
        self.assertEqual(len(first), 1)
        for i, tool in enumerate(("lil_elab", "lil_vm")):
            root = self.checkout(f"other{i}")
            said = self.build(tool, root)
            self.assertEqual(self.logged("object"), ["object reused"], said)
            self.assertEqual(self.logged("file"), ["file built"])
            self.assertEqual(self.kept(tool, root), first)

    def test_an_object_no_longer_used_is_not_handed_on(self):
        self.build("lil_vm", self.a)
        first = self.kept("lil_vm", self.a)
        b = self.checkout("b")
        write(b + "/selfhost/src/shared.loft", "// edited\n")
        self.build("lil_vm", b)
        self.assertEqual(self.logged("object"), ["object compiled"])
        second = self.kept("lil_vm", b)
        self.assertEqual(len(second), 1)
        self.assertNotEqual(second, first)

    def test_objects_that_do_not_arrive_are_compiled(self):
        self.build("lil_vm", self.a)
        self.kept("lil_vm", self.a)
        asset = "objects-lil_vm-linux-x86_64.tar.gz"
        self.offers.files[asset] = self.offers.files[asset][:40]
        self.offers.fails = "objects-lil_middle-linux-x86_64.tar.gz"
        said = self.build("lil_vm", self.checkout("b"))
        self.assertEqual(self.logged("object"), ["object compiled"])
        self.assertIn("no objects of lil_vm: it cannot be read", said)
        self.assertIn("no objects of lil_middle: GitHub answered 503", said)

    def test_a_replaced_file_is_not_held_against_an_old_list(self):
        self.build("lil_vm", self.a)
        self.kept("lil_vm", self.a)
        self.offers.listed = {"objects-lil_vm-linux-x86_64.tar.gz": "sha256:" + "0" * 64}
        self.build("lil_vm", self.checkout("b"))
        self.assertEqual(self.logged("object"), ["object reused"])

    def test_a_tool_built_as_one_program_takes_and_keeps_none(self):
        self.build("cgen", self.a)
        self.assertEqual([a for a in self.offers.asked if a.startswith("objects-")], [])
        self.assertIsNone(self.kept("cgen", self.a))


class Packed(Case):
    """A tool this checkout built, packed for the upload and taken by another checkout."""

    def pack(self, exe):
        code = ("import sys; sys.path.insert(0, sys.argv[1] + '/scripts')\nimport lil_tools_publish as p\n"
                "print(p.pack('lil_elab-1', sys.argv[2], sys.argv[3]))")
        self.packed = os.path.join(self.tmp, "packed.tar.gz")
        p = subprocess.run([sys.executable, "-c", code, self.a, exe, self.packed], env=self.env,
                           capture_output=True, text=True)
        self.assertEqual(p.returncode, 0, p.stderr)
        return p.stdout.strip()

    def test_a_built_tool_reaches_another_checkout_and_starts(self):
        exe = self.run_(LOFT_LIL_TOOLS="local")[0]["lil_elab"]
        write(os.path.join(os.path.dirname(exe), ".loft", "log.txt"), "a run")
        self.assertEqual(self.pack(exe), "None")
        with tarfile.open(self.packed) as tar:
            self.assertEqual(tar.getnames(), ["libcrt_shim_1.so", "lil_elab"])
        entry = self.offer()
        with open(self.packed, "rb") as fh:
            self.offers.files[f"{entry}-linux-x86_64.tar.gz"] = fh.read()
        self.offers.listed = None
        b = self.checkout("b")
        write(self.log, "")
        got = self.run_(b, LOFT_TOOL_CACHE=os.path.join(self.tmp, "none"))[0]["lil_elab"]
        self.assertEqual(self.logged("build"), [])
        self.assertIn("// lil_elab", subprocess.run([got], capture_output=True, text=True, env={}).stdout)

    def test_a_tool_that_lost_its_library_is_not_offered(self):
        exe = self.run_(LOFT_LIL_TOOLS="local")[0]["lil_elab"]
        os.unlink(os.path.join(os.path.dirname(exe), "libcrt_shim_1.so"))
        why = self.pack(exe)
        self.assertEqual(why, "it does not start from an empty directory: exit 1, it said: "
                              "loft: cannot find the native library")


class Ready(Case):
    """`lil_tools_publish.py --ready`."""

    def setUp(self):
        super().setUp()
        sys.path.insert(0, HERE)
        import scratch
        self.stamp = scratch.source_stamp(self.a)
        self.loft = os.path.join(self.a, "target", "release", "loft")
        with open(self.loft, "rb") as fh:
            self.offers.files[f"loft-{self.stamp}-linux-x86_64.gz"] = gzip.compress(fh.read())
        self.entry = {t: self.offer(t, ship=t == "cgen") for t in TOOLS}
        self.offers.listed = None
        for t in TOOLS[:3]:
            self.offers.files[f"state-{t}-{self.stamp}-linux-x86_64.tar.gz"] = b"state"
        self.assertEqual(len(self.offers.files), 8)

    def ask(self, **env):
        code = ("import os, sys; sys.path.insert(0, sys.argv[1] + '/scripts')\nimport lil_tools_fetch as f\n"
                "f.OFFERS = os.environ['OFFERS'] + '/tools'; f.OFFER_LIST = os.environ['OFFERS'] + '/list'\n"
                "f._loads = lambda exe: True\nimport lil_tools_publish as p\nsys.argv[1:] = ['--ready']\n"
                "try:\n    sys.exit(p.main())\nexcept (p.Refused, OSError) as e:\n    sys.exit(f'not known: {e}')")
        p = subprocess.run([sys.executable, "-c", code, self.a], env={**self.env, **env}, capture_output=True, text=True)
        self.assertEqual(self.logged("build") + self.logged("gh"), [])
        return p.returncode, p.stdout.splitlines(), p.stderr

    def test_all_offered(self):
        code, said, err = self.ask()
        self.assertEqual((code, sorted(said)), (0, sorted(
            ["loft: offered", *(f"{t}: offered" for t in TOOLS), *(f"state of {t}: offered" for t in TOOLS[:3])])), err)

    def missing(self, asset, line):
        body = self.offers.files.pop(asset)
        code, said, err = self.ask()
        self.assertEqual((code, [s for s in said if not s.endswith(": offered")]), (3, [line]), err)
        self.offers.files[asset] = body

    def test_each_one_missing(self):
        for t in TOOLS:
            self.missing(f"{self.entry[t]}-linux-x86_64.tar.gz", f"{t}: missing")
        for t in TOOLS[:3]:
            self.missing(f"state-{t}-{self.stamp}-linux-x86_64.tar.gz", f"state of {t}: missing")
        self.missing(f"loft-{self.stamp}-linux-x86_64.gz", "loft: missing")

    def test_the_state_of_another_loft_is_missing(self):
        self.offers.files[f"state-lil_vm-{'0' * 16}-linux-x86_64.tar.gz"] = b"state"
        self.missing(f"state-lil_vm-{self.stamp}-linux-x86_64.tar.gz", "state of lil_vm: missing")

    def test_a_tool_of_the_other_tier_is_missing(self):
        self.offer("cgen")
        self.missing(f"{self.entry['cgen']}-linux-x86_64.tar.gz", "cgen: missing")

    def test_a_tool_offered_without_its_libraries_is_missing(self):
        self.offers.files[f"{self.entry['cgen']}-linux-x86_64.gz"] = b"the program alone"
        self.missing(f"{self.entry['cgen']}-linux-x86_64.tar.gz", "cgen: missing")

    def test_a_checkout_without_its_loft_asks_with_the_offered_one(self):
        for body in (None, LOFT.replace("@STAMP@", "0" * 16)):
            os.unlink(self.loft)
            if body:
                write(self.loft, body, 0o755)
            code, _, err = self.ask()
            self.assertEqual(code, 0, err)
            self.assertEqual(os.listdir(os.path.dirname(self.loft)), ["loft"] if body else [])
            write(self.loft, "", 0o755)
        os.unlink(self.loft)
        self.offers.files.pop(f"loft-{self.stamp}-linux-x86_64.gz")
        code, said, _ = self.ask()
        self.assertEqual((code, [s for s in said if "missing" in s]),
                         (3, ["loft: missing", *(f"{t}: missing" for t in sorted(TOOLS))]))

    def test_no_answer_is_never_ready(self):
        code, said, err = self.ask(OFFERS="http://127.0.0.1:9")
        self.assertEqual((code, said), (1, []))
        self.assertIn("not known", err)
        for status in (403, 500, 503):
            self.offers.status = status
            self.assertEqual(self.ask()[:2], (1, []))

    def test_no_answer_half_way_lists_nothing(self):
        self.offers.fails = f"state-lil_vm-{self.stamp}-linux-x86_64.tar.gz"
        self.assertEqual(self.ask()[:2], (1, []))

    def test_uncommitted_changes_are_not_ready(self):
        write(os.path.join(self.a, "selfhost", "src", "shared.loft"), "// mine\n")
        code, said, err = self.ask()
        self.assertEqual((code, said), (1, []))
        self.assertIn("uncommitted", err)


class StateProof(unittest.TestCase):
    """What `state_proof.py` changes, and how it reads the report of a build."""

    def setUp(self):
        sys.path.insert(0, HERE)
        import state_proof
        self.p = state_proof

    def test_one_letter_of_a_message_in_the_code_changes(self):
        text = '// "a much longer message in a comment"\nfn f() { log("no such file"); g("n_name"); h("a {b} long one"); }\n'
        self.assertEqual(self.p.edited(text), text.replace("no such", "No such"))

    def test_the_file_it_names_has_one(self):
        with open(os.path.join(self.p.ROOT, self.p.LEAF), encoding="utf-8") as fh:
            text = fh.read()
        new = self.p.edited(text)
        self.assertEqual((len(new), sum(a != b for a, b in zip(text, new))), (len(text), 1))

    def test_the_counts(self):
        head = "loft: build times\n   library front ends   wall    "
        ran = lambda line: self.p.ran(head + line, "library front ends")
        self.assertEqual(ran("0.33 s  1 process at most 1 at once, their sum 0.32 s (0.9x), 239 reused\n"), 1)
        self.assertEqual(ran("9.33 s  12 processes at most 4 at once, their sum 0.32 s (0.9x), 3 reused\n"), 12)
        self.assertEqual(ran("0.00 s, 240 reused\n"), 0)
        self.assertIsNone(ran("0.00 s, none: a first build reads every file in the program's front end\n"))
        self.assertIsNone(self.p.ran("lil_vm: offered already, not built\n", "C compiles"))


class UnitTimes(unittest.TestCase):
    """What a table of GitHub lacks because the build reused an object."""

    def test_a_compile_is_taken_from_the_build_that_made_the_same_c(self):
        sys.path.insert(0, os.path.join(HERE, "..", "..", "scripts"))
        import unit_times
        head = "file\tfront_ms\tfront_kib\tcc_ms\tcc_kib\tunit_bytes\tprogram"
        new = [head, "a\t5\t\t\t\t100\tt", "b\t6\t\t70\t700\t200\tt", "c\t7\t\t\t\t300\tt"]
        old = [head, "a\t1\t\t10\t110\t100\tt", "b\t1\t\t20\t120\t200\tt", "c\t1\t\t30\t130\t299\tt"]
        older = [head, "a\t1\t\t11\t111\t100\tt"]
        self.assertEqual(unit_times.with_earlier([new, old, older]), (
            [head, "a\t5\t\t10\t110\t100\tt", new[2], new[3]], 1))


class Publish(unittest.TestCase):
    """The upload, with a stand-in for `gh` and `git`."""

    def test_a_state_is_replaced_and_what_is_old_is_removed_apart(self):
        sys.path.insert(0, os.path.join(HERE, "..", "..", "scripts"))
        import json
        from unittest import mock
        import lil_tools_publish as publish
        old, new = "2020-01-01T00:00:00Z", "2999-01-01T00:00:00Z"
        with tempfile.TemporaryDirectory() as tmp:
            packed = os.path.join(tmp, "state-lil_vm")
            write(packed, "state")
            objects = os.path.join(tmp, "objects-lil_vm")
            write(objects, "objects")
            assets = {"state-lil_vm": old, "gone": old, "stays": old}

            def gh(args, **_):
                if "view" in args:
                    return json.dumps({"assets": [{"name": n, "createdAt": t} for n, t in assets.items()]})
                if "upload" in args:
                    assets[os.path.basename(args[4])] = new
                if "delete-asset" in args:
                    if args[4] == "stays":
                        raise publish.Refused("HTTP 502")
                    del assets[args[4]]
                return "" if "status" in args else "0123456789abcdef"

            with mock.patch.object(publish, "out_of", gh), mock.patch.object(publish, "candidates", lambda *_: []), \
                    mock.patch.object(publish, "state_file", lambda name: packed if name == "lil_vm" else tmp + "/none"), \
                    mock.patch.object(publish, "objects_file", lambda name: objects if name == "lil_vm" else tmp + "/none"), \
                    mock.patch.object(publish, "oldest_system", lambda: ("24.04", "24.04")), \
                    mock.patch.object(sys, "argv", ["publish"]):
                self.assertFalse(publish.main())
                before = dict(assets)
                with mock.patch.object(publish, "oldest_system", lambda: ("24.04", "26.10")), \
                        self.assertRaisesRegex(SystemExit, "offered from Ubuntu 24.04"):
                    publish.main()
                self.assertEqual(assets, before)
                self.assertEqual(assets, {"state-lil_vm": new, "objects-lil_vm": new, "gone": old, "stays": old})
                for argv in (["publish", "--prune", "4", "--dry-run"], ["publish", "--prune", "4"]):
                    self.assertEqual(assets, before)
                    with mock.patch.object(sys, "argv", argv):
                        self.assertFalse(publish.main())
        self.assertEqual(assets, {"state-lil_vm": new, "objects-lil_vm": new, "stays": old})

    def test_every_tool_has_a_readme_and_tests(self):
        import scratch
        for name in scratch.tools():
            d = os.path.join(HERE, "..", "..", "tools", name)
            self.assertTrue(os.path.isfile(os.path.join(d, "README.md")), name)
            self.assertTrue(any(f.endswith(".loft") for f in os.listdir(os.path.join(d, "tests"))), name)

    def test_a_program_for_a_newer_c_library_is_not_offered(self):
        sys.path.insert(0, os.path.join(HERE, "..", "..", "scripts"))
        from unittest import mock
        import lil_tools_publish as publish
        self.assertRegex(publish.oldest_system()[0], r"^\d\d\.\d\d$")
        with tempfile.TemporaryDirectory() as tmp, \
                mock.patch.object(os, "confstr", lambda _: "glibc 2.39", create=True):
            exe = os.path.join(tmp, "lil_vm")
            write(exe, "#!/bin/sh\n# GLIBC_2.2.5 GLIBC_2.39\nexit 2\n", 0o755)
            self.assertIsNone(publish.pack("lil_vm-1", exe, tmp + "/packed"))
            self.assertIsNone(publish.pack("loft-1", exe, tmp + "/packed"))
            write(os.path.join(tmp, "lib.so"), "GLIBC_2.4 GLIBC_2.43")
            self.assertEqual(publish.pack("lil_vm-1", exe, tmp + "/packed"), "lib.so: it asks for glibc 2.43")
            self.assertEqual(publish.pack("loft-1", tmp + "/lib.so", tmp + "/packed"), "it asks for glibc 2.43")


class Crossing(Case):
    """Each way a build can be out of reach, on a machine without a build and on one that holds a
    build of other sources: the run never takes the old one, and says where its tool came from."""

    def machines(self):
        """The two machines in turn; yields the program the second one holds, `None` for the first."""
        shared = os.path.join(self.a, "selfhost", "src", "shared.loft")
        for stale in (False, True):
            shutil.rmtree(os.path.join(self.a, "target", "selfhost-tools"), True)
            old = None
            if stale:
                write(shared, "// before\n")
                old = self.run_(LOFT_LIL_TOOLS="local")[0]["lil_elab"]
                write(shared, "// shared\n")
            write(self.log, "")
            with self.subTest("a stale build" if stale else "no build"):
                yield old
                if old:
                    self.assertTrue(os.path.isfile(old), "the old build is left where it was")

    def builds(self, said, names="lil_elab", **env):
        for old in self.machines():
            got, err = self.run_(names=names, **env)
            self.assertNotEqual(got["lil_elab"], old)
            self.assertEqual(len(self.logged("build")), 1, err)
            self.assertIn(said, err)
            self.assertIn("lil_elab built here", err)

    def test_offline(self):
        self.offer()
        self.builds("GitHub is not reached", OFFERS="http://127.0.0.1:9")

    def test_not_logged_in(self):
        self.say(fail="To get started with GitHub CLI, please run:  gh auth login")
        self.builds("gh: To get started with GitHub CLI")

    def test_an_offered_build_needs_no_login(self):
        self.offer()
        self.say(fail="To get started with GitHub CLI, please run:  gh auth login")
        for old in self.machines():
            got, err = self.run_()
            self.assertNotEqual(got["lil_elab"], old)
            self.assertEqual(self.logged(""), [], err)

    def test_the_build_of_a_pull_request_or_a_fork(self):
        for other in ({"event": "pull_request"}, {"repo": "someone/loft"}):
            self.fits(**other)
            self.builds("GitHub keeps no build of it")

    def test_an_uncommitted_edit(self):
        self.offer()
        self.fits()
        edited = os.path.join(self.a, "selfhost", "crt", "src", "crt.loft")
        write(edited, "// mine\n")
        self.builds("selfhost/crt/src/crt.loft")

    def test_two_checkouts_at_once(self):
        self.offer()
        b = self.checkout("b")
        for old in self.machines():
            shutil.rmtree(os.path.join(b, "target", "selfhost-tools"), True)
            runs = [self.start(r) for r in (self.a, b)]
            out = [p.communicate(timeout=60) for p in runs]
            self.assertEqual([p.returncode for p in runs], [0, 0], out)
            self.assertEqual(self.logged("build"), [])
            got = [json.loads(o)["lil_elab"] for o, _ in out]
            self.assertNotIn(old, got)
            self.assertNotEqual(*got)

    def test_a_machine_with_an_older_c_library(self):
        self.offer(body=b"#!/bin/sh\necho \"version \\`GLIBC_2.39' not found\" >&2\nexit 1\n")
        self.builds("does not start on this system")

    def test_a_build_github_no_longer_keeps(self):
        self.fits()
        say = json.loads(read(os.path.join(self.gh, "say.json")))
        for kept in say["artifacts"]:
            kept["expired"] = True
        write(os.path.join(self.gh, "say.json"), json.dumps(say))
        self.builds("GitHub keeps no build of it")


class Cache(Case):
    def setUp(self):
        super().setUp()
        self.env["LOFT_LIL_TOOLS"] = "local"
        self.env["LOFT_TOOL_CACHE"] = self.keep

    def test_two_checkouts_on_equal_sources_share_a_build(self):
        b = self.checkout("deeper/b")
        first, _ = self.run_()
        second, _ = self.run_(b)
        self.assertEqual(first, second)
        self.assertEqual(len(self.logged("build")), 1)
        self.assertTrue(first["lil_elab"].startswith(self.keep), first)

    def test_two_that_want_one_tool_at_once_build_it_once(self):
        b = self.checkout("b")
        go = os.path.join(self.a, "go")
        first = self.start(self.a, BUILD_UNTIL=go)
        self.wait_for_build()
        second = self.start(b, BUILD_UNTIL=go)
        # The first build ends only after the second run has said that it waits for it.
        said = next((line for line in second.stderr if "being built by " in line), "")
        write(go, "")
        out = [p.communicate(timeout=60)[0] for p in (first, second)]
        self.assertTrue(said, "the second run waited for nothing")
        self.assertEqual(out[0], out[1])
        self.assertTrue(json.loads(out[0])["lil_elab"])
        self.assertEqual(len(self.logged("build")), 1)

    def test_the_next_builds_when_a_builder_is_killed(self):
        first = self.start(BUILD_SECONDS="5")
        self.wait_for_build()
        first.send_signal(signal.SIGKILL)
        first.communicate()
        self.run_()
        self.assertEqual(len(self.logged("build")), 2)

    def rebuilds(self, change, **env):
        self.run_()
        write(self.log, "")
        change()
        self.run_(**env)
        return len(self.logged("build")) == 1

    def edit(self, path, compiler=False):
        def go():
            write(os.path.join(self.a, path), f"// edited {time.time_ns()}\n")
            if compiler:
                self.compiler(self.a)
        return go

    def test_every_input_moves_the_digest(self):
        for path, compiler in (("selfhost/src/shared.loft", 0), ("selfhost/bench/lil_elab.loft", 0),
                               ("selfhost/loft.toml", 0), ("selfhost/crt/src/crt.loft", 0),
                               ("default/a.loft", 0), ("src/x.rs", 1)):
            with self.subTest(path):
                self.assertTrue(self.rebuilds(self.edit(path, compiler)))
        for k, v in (("LOFT_NO_PARK", "1"), ("LOFT_C_UNITS", "0"), ("LOFT_INLINE_COUNT_BRACES", "1"),
                     ("LOFT_CC", "gcc"), ("CPATH", "/x"), ("LOFT_LIL_STAGE_TOOL_BUILD", "ship")):
            with self.subTest(k):
                self.assertTrue(self.rebuilds(lambda: None, **{k: v}))
                shutil.rmtree(self.keep)

    def test_what_cannot_change_a_tool_moves_nothing(self):
        for path in ("selfhost/crt/tests/t.loft", "selfhost/crt/native-auto/made.c", "src/c/rt.h",
                     "selfhost/src/unused.loft"):
            with self.subTest(path):
                self.assertFalse(self.rebuilds(self.edit(path)))
        for k in ("LOFT_SUITE_DIR", "LOFT_C_UNITS_JOBS", "LOFT_LIL_CGEN", "LOFT_TIMING"):
            with self.subTest(k):
                self.assertFalse(self.rebuilds(lambda: None, **{k: "3"}))

    def test_the_stdlib_counted_is_the_one_the_compiler_reads(self):
        # `a`'s compiler, run for `b`: it reads `a`'s default/.
        b = self.checkout("b")
        theirs = os.path.join(b, "target", "release", "loft")
        os.unlink(theirs)
        os.symlink(os.path.join(self.a, "target", "release", "loft"), theirs)
        self.run_(b)
        write(os.path.join(self.a, "default", "a.loft"), "// other std\n")
        got, _ = self.run_(b)
        self.assertEqual(len(self.logged("build")), 2)
        self.assertIn("other std", subprocess.run([got["lil_elab"]], capture_output=True, text=True).stdout)

    def test_a_source_written_during_the_build_keeps_nothing(self):
        p = self.start(BUILD_SECONDS="3")
        self.wait_for_build()
        shared = os.path.join(self.a, "selfhost", "src", "shared.loft")
        text = read(shared)
        write(shared, "// a probe\n")
        write(shared, text)
        out, err = p.communicate(timeout=60)
        self.assertTrue(os.access(json.loads(out)["lil_elab"], os.X_OK), err)
        self.assertIn("for this run alone", err)
        self.run_()
        self.assertEqual(len(self.logged("build")), 2)

    def entries(self, tool=""):
        return sorted(e for e in os.listdir(self.keep) if e.startswith(tool) and not e.startswith("."))

    def age(self, entry, days=3):
        old = time.time() - days * 86400
        os.utime(os.path.join(self.keep, entry), (old, old))

    def test_the_longest_unused_goes_first_and_only_over_the_limit(self):
        self.run_(names=STAGES)
        kept = self.entries()
        for i, e in enumerate(kept):
            self.age(e, 5 - i)
        self.run_(names="cgen")
        self.assertEqual(len(self.entries()), 4, "under the limit nothing goes")
        for i, e in enumerate(kept):
            write(os.path.join(self.keep, e, "pad"), "x" * (600 << 10))
            self.age(e, 5 - i)
        self.run_(names="cgen", LOFT_CGEN_TOOL_BUILD="ship", LOFT_TOOL_CACHE_MB="1")
        self.assertEqual([e in self.entries() for e in kept], [False, False, True])

    def test_a_tool_used_lately_stays(self):
        self.run_()
        self.run_(names="cgen", LOFT_TOOL_CACHE_MB="0")
        self.assertEqual(len(self.entries()), 2)

    def test_a_tool_a_run_holds_stays(self):
        p = self.start(HOLD="1")
        p.stdout.readline()
        self.age(self.entries()[0])
        self.run_(names="cgen", LOFT_TOOL_CACHE_MB="0")
        self.assertEqual(len(self.entries("lil_elab")), 1)
        p.communicate("")
        self.run_(names="lil_vm", LOFT_TOOL_CACHE_MB="0")
        self.assertEqual(self.entries("lil_elab"), [], "no longer held, it goes")

    @unittest.skipUnless(os.path.isdir("/proc/self"), "reads /proc")
    def test_a_tool_that_runs_stays(self):
        got, _ = self.run_()
        shutil.copy(shutil.which("bash"), got["lil_elab"])
        p = subprocess.Popen([got["lil_elab"], "-c", "read x"], stdin=subprocess.PIPE)
        try:
            self.age(self.entries()[0])
            self.run_(names="cgen", LOFT_TOOL_CACHE_MB="0")
            self.assertEqual(len(self.entries("lil_elab")), 1)
        finally:
            p.communicate()


class Tests(unittest.TestCase):
    """The tests beside a tool, on stand-in tools: a script that copies a file."""

    def setUp(self):
        from unittest import mock
        sys.path.insert(0, os.path.join(HERE, "..", "..", "scripts"))
        import tool_tests
        self.tests = tool_tests
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.dir = tmp.name
        here = mock.patch.object(tool_tests, "ROOT", self.dir)
        here.start()
        self.addCleanup(here.stop)
        self.top = os.path.join(self.dir, "tools", "cgen", "tests")
        write(os.path.join(self.top, "one.loft"), "fn main() {}\n")
        write(os.path.join(self.top, "steps"), "# copied\n{tool} {program} {out}/a\n{loft} {program} {out}/b\n"
                                               "same {out}/a {out}/b\n")
        self.good, self.bad = os.path.join(self.dir, "good"), os.path.join(self.dir, "bad")
        write(self.good, '#!/bin/sh\necho "copies $1"\n[ -n "$1" ] || exit 2\ncat "$1" > "$2"\n', 0o755)
        write(self.bad, '#!/bin/sh\n(cat "$1"; echo "// more") > "$2"\n', 0o755)

    def test_a_tool_that_writes_something_else_fails(self):
        self.assertEqual(self.tests.failures("cgen", self.good, self.good), [])
        ((test, why),) = self.tests.failures("cgen", self.bad, self.good)
        self.assertEqual(test, "one.loft")
        self.assertIn("line 2 differs:\n  a: // more\n  b: (the end)", why)

    def test_a_program_with_steps_of_its_own(self):
        for steps, fails in (("exit 2 {tool}\nsays copies\n", None), ("exit 3 {tool}\n", "exit 2"),
                             ("{tool}\n", "exit 2"), ("exit 2 {tool}\nsays moves\n", "it printed:\n  copies"),
                             ("{tol}\n", "is no step"), ("{out}/none\n", "No such file"),
                             ("same {out}/a {program}\n", "No such file")):
            with self.subTest(steps):
                write(os.path.join(self.top, "one.steps"), steps)
                got = self.tests.failures("cgen", self.good, self.good)
                self.assertEqual(len(got), 1 if fails else 0, got)
                self.assertIn(fails or "", got[0][1] if got else "")

    def test_a_tool_without_tests_fails(self):
        shutil.rmtree(self.top)
        self.assertEqual(self.tests.report("cgen", self.good, self.good), 1)

    def test_a_tool_that_fails_its_tests_is_not_offered(self):
        import json
        from unittest import mock
        import lil_tools_publish as publish
        state = os.path.join(self.dir, "state")
        write(state, "state")
        for exe, offered in ((self.good, ["asset", "state"]), (self.bad, [])):
            tool = os.path.join(self.dir, os.path.basename(exe) + "-build", "cgen")
            write(tool, read(exe), 0o755)
            sent = []

            def gh(args, **_):
                if "upload" in args:
                    sent.append(args[4])
                return json.dumps({"assets": []}) if "view" in args else "" if "status" in args else "0123456789"

            def pack(_key, _exe, packed):
                write(packed, "x")
            with mock.patch.object(publish, "out_of", gh), mock.patch.object(publish, "pack", pack), \
                    mock.patch.object(publish, "candidates", lambda *_, t=tool: [("cgen-1", t)]), \
                    mock.patch.object(publish, "state_file", lambda n: state if n == "cgen" else self.dir + "/none"), \
                    mock.patch.object(publish, "objects_file", lambda n: self.dir + "/none"), \
                    mock.patch.object(publish, "oldest_system", lambda: ("24.04", "24.04")), \
                    mock.patch.object(sys, "argv", ["publish", "--only", "cgen", "--loft", self.good]):
                self.assertEqual(publish.main(), 0 if offered else 1)
            self.assertEqual(len(sent), len(offered), sent)


def names_a_tool(path, text, tools):
    """The lines of a script that state what a tool's `loft.toml` is the home of: its program, or
    a list of tools.  Comments and documentation may; calling one tool by its name is no list."""
    program = re.compile(r"\b(" + "|".join(tools) + r")\.loft\b")
    out = []
    if path.endswith(".py"):
        tree = ast.parse(text)
        docs = {id(n.body[0].value) for n in ast.walk(tree)
                if isinstance(n, (ast.Module, ast.FunctionDef, ast.ClassDef)) and n.body
                and isinstance(n.body[0], ast.Expr)}
        for n in ast.walk(tree):
            if isinstance(n, ast.Constant) and isinstance(n.value, str) and id(n) not in docs \
                    and program.search(n.value):
                out.append(n.lineno)
            if isinstance(n, (ast.Tuple, ast.List, ast.Set)) \
                    and sum(isinstance(e, ast.Constant) and e.value in tools for e in n.elts) > 1:
                out.append(n.lineno)
        return sorted(set(out))
    listed = re.compile(r"[\[(][^\])]*\b(?:runner|" + "|".join(tools) + r")\b[ ,]+(?:" + "|".join(tools) + r")\b")
    for i, line in enumerate(text.splitlines(), 1):
        if not line.lstrip().startswith("#") and (program.search(line) or listed.search(line)):
            out.append(i)
    return out


class List(Case):
    def fifth(self, entry="../../selfhost/bench/fifth.loft", ours='tier = "semantics"\n'):
        write(os.path.join(self.a, "tools", "fifth", "scripts.toml"), ours)
        write(os.path.join(self.a, "tools", "fifth", "loft.toml"),
              '[package]\nname = "fifth"\nversion = "0.1.0"\nloft = ">=2026.12"\n\n[library]\n'
              f'entry = "{entry}"\n')
        write(os.path.join(self.a, "selfhost", "bench", "fifth.loft"), "use shared;\n// fifth\n")
        self.commit(self.a)

    def test_a_directory_alone_adds_a_tool(self):
        self.fifth()
        got, _ = self.run_(names="fifth")
        self.assertEqual(self.logged("build"), ["build fifth semantics"])
        self.assertIn("// fifth", subprocess.run([got["fifth"]], capture_output=True, text=True).stdout)
        shutil.rmtree(os.path.join(self.a, "target", "selfhost-tools"))
        write(self.log, "")
        # The workflow's build of it, then the pre-release's.
        self.fits(names=("lil-bin-fifth",))
        _, err = self.run_(names="fifth")
        self.assertIn("fifth fetched, built on GitHub", err)
        shutil.rmtree(os.path.join(self.a, "target", "selfhost-tools"))
        self.offer("fifth")
        _, err = self.run_(names="fifth")
        self.assertIn("fifth fetched from GitHub's tools pre-release", err)
        self.assertEqual(self.logged("build"), [])
        for ask, want in (("workflow-builds", [*TOOLS, "fifth"]), ("tools", sorted([*TOOLS, "fifth"]))):
            said = subprocess.run([sys.executable, os.path.join(self.a, "selfhost", "bench", "scratch.py"), ask],
                                  capture_output=True, text=True, env=self.env).stdout
            self.assertEqual(sorted(json.loads(said)), sorted(want))

    def test_a_wrong_key_or_tier_is_named(self):
        for about, said in (({"ours": 'teir = "ship"\n'}, "no key teir"),
                            ({"ours": 'tier = "fast"\n'}, "tier is 'fast'"),
                            ({"ours": ""}, "tier is None"),
                            ({"entry": "../../selfhost/bench/sixth.loft"}, "names no file")):
            with self.subTest(said):
                self.fifth(**about)
                p = self.start()
                self.assertIn(said, p.communicate(timeout=60)[1])
                self.assertNotEqual(p.returncode, 0)

    def test_no_script_states_a_tools_facts(self):
        listed = subprocess.run(["git", "-C", ROOT, "ls-files", "scripts", "selfhost", ".github", "Makefile"],
                                check=True, capture_output=True, text=True).stdout.split("\n")
        found = []
        for f in listed:
            if not f.endswith((".py", ".sh", ".yml")) and f != "Makefile" or f.endswith("tool_cache_test.py"):
                continue
            for line in names_a_tool(f, read(os.path.join(ROOT, f)), TOOLS):
                found.append(f"{f}:{line}")
        home = [f for f in found if f.startswith("selfhost/bench/scratch.py:")]
        self.assertEqual([f for f in found if f not in home], [], "read it from scratch.tools()")
        self.assertEqual(len(home), 1, "scratch.STAGES alone lists the stages")

    def test_that_guard_fires(self):
        for path, text in (("a.py", 'x = ["lil_elab", "cgen"]'), ("a.py", 'x = f"{root}/front/cgen.loft"'),
                           ("a.sh", "loft --ship selfhost/front/cgen.loft"), ("a.yml", "tool: [runner, cgen]")):
            self.assertEqual(names_a_tool(path, text, TOOLS), [1], text)
        for path, text in (("a.py", '"""Builds cgen.loft."""\nx = tool("cgen")'), ("a.sh", "# cgen.loft\n$out/cgen")):
            self.assertEqual(names_a_tool(path, text, TOOLS), [], text)


class Starting(unittest.TestCase):
    def test_a_tool_that_does_not_start_is_told_from_one_that_does(self):
        sys.path.insert(0, HERE)
        import scratch
        with tempfile.TemporaryDirectory() as d:
            def tool(body, mode=0o755):
                path = os.path.join(d, "tool")
                with open(path, "w", encoding="utf-8") as f:
                    f.write(body)
                os.chmod(path, mode)
                return scratch.not_started(path)
            self.assertIsNone(tool("#!/bin/sh\necho 'usage: tool <image>' >&2\nexit 2\n"))
            lost = "error while loading shared libraries: libcrt_shim_1.so: cannot open shared object file"
            self.assertEqual(tool(f"#!/bin/sh\necho 'tool: {lost}' >&2\nexit 127\n"), "tool: " + lost)
            self.assertIn("no message", tool("#!/bin/sh\nkill -9 $$\n"))
            self.assertIn("ermission", tool("#!/bin/sh\n", 0o644))
            self.assertIn("No such file", scratch.not_started(os.path.join(d, "none")))


if __name__ == "__main__":
    unittest.main()
