"""Plan @PLN238 probe. Write a load-limit variant of an emitted unit: NUM/DEN is the maximum load."""
import sys
if len(sys.argv) != 5 or sys.argv[1] in ("-h", "--help"):
    print(__doc__ + "\nusage: loadvar.py <unit.c> <out.c> <num> <den>")
    sys.exit(0 if sys.argv[1:2] in (["-h"], ["--help"]) else 2)
src, out, num, den = sys.argv[1], sys.argv[2], int(sys.argv[3]), int(sys.argv[4])
s = open(src, encoding='utf-8').read()
subs = [
    ('{ return (uint64_t) length * 2 >= elms; }',
     f'{{ return (uint64_t) length * {den} >= (uint64_t) elms * {num}; }}'),
    ('uint64_t need = (loft_h_words_for(cx, (uint64_t) count) - LOFT_H_RESERVED) * 2;',
     f'uint64_t need = (uint64_t) count * {den} / {num} + 1;'),
    ('uint64_t want = loft_h_room_for_buckets(cx, (uint64_t) count * 2, sb);',
     f'uint64_t want = loft_h_room_for_buckets(cx, (uint64_t) count * {den} / {num} + 1, sb);'),
]
for a, b in subs:
    n = s.count(a)
    assert n == 1, (a, n)
    if (num, den) != (1, 2): s = s.replace(a, b)
open(out, 'w', encoding='utf-8').write(s)
print(out, 'ok')
