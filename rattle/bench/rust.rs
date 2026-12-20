//! The Rust side of the benchmark: the same workload as bench/src/main.rt,
//! over the shipping civil.rs.

#[path = "../../src/civil.rs"]
mod civil;

use civil::*;

fn main() {
    let n: i64 = 5_000_000;
    let mut acc: i64 = 0;
    let mut i: i64 = 0;
    while i < n {
        acc = acc + days_from_civil(1970 + i % 100, 1 + i % 12, 1 + i % 28);
        let (y, m, d) = civil_from_days(i * 7 - 100_000);
        acc = acc + y + m + d;
        i = i + 1;
    }
    println!("{}", acc);
}
