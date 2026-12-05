use std::collections::HashMap;
use std::time::Instant;
fn enc(x: i64, y: i64) -> i64 { (x + 1048576) * 2097152 + (y + 1048576) }
fn build_index(xs: &[i64], ys: &[i64]) -> HashMap<i64, i64> {
    let mut c = HashMap::new();
    for i in 0..xs.len() { c.insert(enc(xs[i], ys[i]), i as i64); }
    c
}
fn main() {
    let xs: Vec<i64> = (0..100000).map(|i| i % 400).collect();
    let ys: Vec<i64> = (0..100000).map(|i| i / 400).collect();
    let n = 40; let t = Instant::now(); let mut sink = 0;
    for _ in 0..n { let h = build_index(&xs, &ys); sink += h.len(); }
    println!("rust build_index {} ns/op sink {}", t.elapsed().as_nanos() / n as u128, sink);
}
