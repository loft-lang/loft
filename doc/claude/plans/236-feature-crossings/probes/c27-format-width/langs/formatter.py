import datetime
class Table:
    def __init__(self, rows): self.rows = rows
    def __format__(self, spec): return f"spec={spec!r}"
t = Table(["a", "b"]); d = datetime.date(2026, 12, 9)
print(f"[{t}] [{t:80}] [{t:>10}] [{d:%Y-%m}] [{len(t.rows)} rows]")
