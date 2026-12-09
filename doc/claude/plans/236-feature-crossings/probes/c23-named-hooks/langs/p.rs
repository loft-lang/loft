use std::io::{Cursor, Read};
struct C { n: i32 }
impl Iterator for C { type Item = i32; fn next(&mut self) -> Option<i32> { self.n += 1; if self.n > 2 { None } else { Some(self.n) } } }
impl C { #[allow(dead_code)] fn next(&mut self) -> &'static str { "own" } }
fn main() {
  let mut it = "abc".chars(); let a = it.next(); let b = it.next();
  let mut f = Cursor::new(b"abc".to_vec()); let mut one = [0u8; 1]; f.read(&mut one).unwrap();
  let mut c = C { n: 0 };
  let own = c.next();
  let v: Vec<i32> = C { n: 0 }.collect();
  let mut d = C { n: 0 }; let via_trait = Iterator::next(&mut d);
  println!("rust {:?} {:?} | position {} | c.next() {} Iterator::next {:?} | for {:?}", a, b, f.position(), own, via_trait, v);
}
