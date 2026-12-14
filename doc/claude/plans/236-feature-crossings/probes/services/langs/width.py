class Table:
    def __init__(self, n): self.n = n
    def __format__(self, spec): return f"table spec={spec!r}"
t = Table(3); print(f"[{t}] [{t:80}] [{t:>10}]")
