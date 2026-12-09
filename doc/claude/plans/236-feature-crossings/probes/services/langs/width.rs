use std::fmt;
struct Table { n: usize }
impl fmt::Display for Table {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match f.width() { Some(w) => write!(f, "table laid out in {w} columns, {} rows", self.n), None => write!(f, "table") }
    }
}
fn main() { let t = Table { n: 3 }; println!("[{t}] [{t:80}] [{t:>10}]"); }
