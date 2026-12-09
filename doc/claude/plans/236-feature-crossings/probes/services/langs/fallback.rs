fn main() { let n: Option<i64> = None; println!("n={} n={:?}", n.map_or("-".to_string(), |v| v.to_string()), n); }
