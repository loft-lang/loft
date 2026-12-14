// Rust: `impl Mul<V2> for f64` is admitted because V2 is local (the orphan rule).
use std::ops::{Mul, Sub};
#[derive(Clone, Copy)] struct V2 { x: f64, y: f64 }
impl Mul<V2> for f64 { type Output = V2; fn mul(self, v: V2) -> V2 { V2 { x: self * v.x, y: self * v.y } } }
impl Sub<V2> for f64 { type Output = V2; fn sub(self, v: V2) -> V2 { V2 { x: self - v.x, y: self - v.y } } }
fn main() { let a = V2 { x: 1.0, y: 2.0 }; let b = 2.0 * a; let c = 10.0 - a; println!("{} {} {} {}", b.x, b.y, c.x, c.y); }
