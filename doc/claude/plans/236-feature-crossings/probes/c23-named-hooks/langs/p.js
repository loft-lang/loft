const it = "abc"[Symbol.iterator](); const a = it.next().value, b = it.next().value;
class C { constructor(){ this.n = 0 } [Symbol.iterator](){ return { next: () => ({ value: ++this.n, done: this.n > 2 }) } } next(){ return "own" } }
const c = new C();
console.log("js", a, b, "| c.next()", c.next(), "| for", [...new C()]);
