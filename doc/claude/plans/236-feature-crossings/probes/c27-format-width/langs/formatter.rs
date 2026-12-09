use std::fmt;
struct Table { rows: Vec<&'static str> }
impl fmt::Display for Table { fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, "width={:?} alt={} prec={:?}", f.width(), f.alternate(), f.precision()) } }
fn main() { let t = Table { rows: vec!["a", "b"] }; println!("[{t}] [{t:#40.3}] [{} rows]", t.rows.len()); }
