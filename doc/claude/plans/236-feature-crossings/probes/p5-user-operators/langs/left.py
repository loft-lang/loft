# Python: the left operand's __mul__ declines, then the right operand's reflected __rmul__ runs.
class V2:
    def __init__(s, x, y): s.x, s.y = x, y
    def __rmul__(s, k): return V2(k * s.x, k * s.y)
    def __rsub__(s, k): return V2(k - s.x, k - s.y)
a = V2(1.0, 2.0); b = 2.0 * a; c = 10.0 - a
print(f"{b.x:g} {b.y:g} {c.x:g} {c.y:g}")
