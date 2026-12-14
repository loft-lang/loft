import io
it = iter("abc"); a = next(it); b = next(it)
f = io.StringIO("abc"); f.read(1); pos = f.tell()
class C:
    def __init__(s): s.n = 0
    def __iter__(s): return s
    def __next__(s):
        s.n += 1
        if s.n > 2: raise StopIteration
        return s.n
    def next(s): return "own"
c = C()
print("python", a, b, "| tell", pos, "| next(c)", next(c), "c.next()", c.next(), "| for", [x for x in C()])
