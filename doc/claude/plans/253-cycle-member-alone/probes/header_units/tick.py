# Copyright (c) 2026 Jurjen Stellingwerff
# SPDX-License-Identifier: LGPL-3.0-or-later
"""tick.py FILE...: the program's clock answers user instructions / 1000, so each row counts its own (Linux)."""
import sys

if "--help" in sys.argv:
    print(__doc__)
    sys.exit(0)
P='''#include <linux/perf_event.h>
#include <sys/syscall.h>
#include <unistd.h>
#include <string.h>
extern long syscall(long, ...);
static int64_t trial_instr(void) {
    static int fd = -1; long long v = 0;
    if (fd < 0) { struct perf_event_attr a; memset(&a, 0, sizeof a); a.size = sizeof a; a.type = 0; a.config = 1;
        a.exclude_kernel = 1; a.exclude_hv = 1; fd = (int) syscall(SYS_perf_event_open, &a, 0, -1, -1, 0); if (fd < 0) abort(); }
    if (read(fd, &v, 8) != 8) abort();
    return v / 1000;
}
'''
h='static int64_t loft_ticks(loft_cx *cx) {'
for f in sys.argv[1:]:
    s=open(f, encoding='utf-8').read()
    if 'trial_instr' in s: continue
    assert s.count(h)==1,f
    open(f, 'w', encoding='utf-8').write(s.replace(h,P+h+'\n    return trial_instr();'))
