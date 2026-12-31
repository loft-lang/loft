#!/usr/bin/env python3
"""How many files of a program an edit of ONE body still builds with their whole group.

usage: cycle_files.py HEADERS_DIR [SINCE]

Reads the headers a build wrote (LOFT_WRITE_HEADERS) and asks what the driver asks:
which files use each other (the groups, `ordered_groups`), and which of them hold a function on
a circle of calls that crosses a file (`in_call_cycles`, both in src/per_file_build.rs).
With SINCE (a date for `git log`) also a line per file on such a circle, the most edited first:
the commits that changed it, its functions on a circle, how many functions that circle has, and
the shortest circle through the file that leaves it.
"""
import collections
import glob
import os
import subprocess
import sys


def sccs(n, edges):
    index, low, on, stack, out, count = [None] * n, [0] * n, [False] * n, [], [], 0
    for root in range(n):
        if index[root] is not None:
            continue
        work = [(root, iter(edges[root]))]
        index[root] = low[root] = count
        count += 1
        stack.append(root)
        on[root] = True
        while work:
            v, it = work[-1]
            for w in it:
                if index[w] is None:
                    index[w] = low[w] = count
                    count += 1
                    stack.append(w)
                    on[w] = True
                    work.append((w, iter(edges[w])))
                    break
                if on[w]:
                    low[v] = min(low[v], index[w])
            else:
                work.pop()
                if work:
                    low[work[-1][0]] = min(low[work[-1][0]], low[v])
                if low[v] == index[v]:
                    group = []
                    while True:
                        w = stack.pop()
                        on[w] = False
                        group.append(w)
                        if w == v:
                            break
                    out.append(group)
    return out


def shortest(own, edges, home, circle_of):
    """The shortest circle of calls through one of the functions `own` that leaves their file."""
    best = None
    for a in own:
        start = (a, False)
        came, queue = {start: None}, collections.deque([start])
        while queue:
            at = queue.popleft()
            for w in edges[at[0]]:
                if circle_of.get(w) != circle_of[a]:
                    continue
                step = (w, at[1] or home[w] != home[a])
                if step == (a, True):
                    path, x = [a], at
                    while x:
                        path.append(x[0])
                        x = came[x]
                    if best is None or len(path) < len(best):
                        best = path[::-1]
                    queue.clear()
                    break
                if step not in came:
                    came[step] = at
                    queue.append(step)
    return best or []


def edits_since(since):
    """How many commits changed each file, by its base name.  Every commit counts, side branches too:
    with a path given, git leaves some out, and which ones hangs on the head it starts from."""
    log = subprocess.run(["git", "log", "--no-merges", f"--since={since}", "--format=tformat:@@%h", "--name-only"],
                         capture_output=True, text=True, encoding="utf-8", check=True).stdout
    count = collections.Counter()
    for commit in log.split("@@")[1:]:
        count.update({os.path.basename(f) for f in commit.split()[1:] if f.endswith(".loft") and "/src/" in f})
    return count


def main():
    if sys.argv[1:] in (["-h"], ["--help"]):
        print(__doc__)
        return
    if len(sys.argv) not in (2, 3):
        sys.exit(__doc__)
    files = sorted(glob.glob(os.path.join(sys.argv[1], "*.keys")))
    node, home, calls, uses, named = {}, [], [], [], {}
    for i, f in enumerate(files):
        name = ""
        with open(f, encoding="utf-8", errors="replace") as fh:
            for line in fh:
                if line.startswith("@file "):
                    name = os.path.basename(line[6:].strip())
                elif line.startswith("@use "):
                    uses.append((i, line[5:].split("\t")[0].strip()))
                elif line.startswith("@calls "):
                    _, _, own, *callees = line.split()
                    if own not in node:
                        node[own] = len(home)
                        home.append(i)
                    calls.append((own, callees))
        # A header is named `package.file.hdr…`; a `use` names `package::file`.
        named[os.path.basename(f).split(".hdr")[0].replace(".", "::")] = i
        files[i] = name or os.path.basename(f)
    edges = [[] for _ in home]
    for own, callees in calls:
        edges[node[own]] += [node[c] for c in callees if c in node]
    hung, circles, circle_of, size = set(), [], {}, {}
    for g in sccs(len(home), edges):
        at = {home[n] for n in g}
        if len(at) > 1:
            circles.append((len(g), at))
            hung |= at
            for n in g:
                circle_of[n], size[n] = len(circles), len(g)
    links = [[] for _ in files]
    missing = 0
    for i, u in uses:
        if u in named:
            links[i].append(named[u])
        else:
            missing += 1
    print(f"files {len(files)}, functions with calls {len(home)}, uses not found {missing}")
    print(f"files on a circle of calls over more than one file: {len(hung)}")
    for n, at in sorted(circles, key=lambda c: -c[0]):
        print(f"  {n} functions in {len(at)} files")
    for g in sorted(sccs(len(files), links), key=len, reverse=True):
        if len(g) > 1:
            on = hung & set(g)
            print(f"group of {len(g)} files, {len(on)} on such a circle, {len(g) - len(on)} built alone after an edit of a body")
    if len(sys.argv) == 2:
        return
    edits, key = edits_since(sys.argv[2]), {n: k for k, n in node.items()}

    def said(n):
        return files[home[n]].removesuffix(".loft") + "::" + key[n].rsplit("::", 1)[-1].removeprefix("n_")

    all_edits = sum(edits[f] for f in files)
    print(f"edits of these files since {sys.argv[2]}: {all_edits}, "
          f"on such a circle {sum(edits[files[i]] for i in hung)}")
    print("edits\tfile\tfunctions\tof a circle of\tthe shortest circle")
    for i in sorted(hung, key=lambda i: (-edits[files[i]], files[i])):
        own = [n for n in circle_of if home[n] == i]
        sizes = ", ".join(str(n) for n in sorted({size[n] for n in own}, reverse=True))
        way = " > ".join(said(n) for n in shortest(own, edges, home, circle_of))
        print(f"{edits[files[i]]}\t{files[i]}\t{len(own)}\t{sizes}\t{way}")


main()
