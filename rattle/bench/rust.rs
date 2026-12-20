//! The Rust side of the benchmark: the same workload as bench/src/main.rt,
//! over the shipping civil.rs and sort.rs.

#[path = "../../src/civil.rs"]
mod civil;
#[path = "../../src/sort.rs"]
mod sort;

use civil::*;
use sort::*;

fn main() {
    let mut acc: i64 = 0;

    // Calendar math.
    let n: i64 = 3_000_000;
    let mut i: i64 = 0;
    while i < n {
        acc = acc + days_from_civil(1970 + i % 100, 1 + i % 12, 1 + i % 28);
        let (y, m, d) = civil_from_days(i * 7 - 100_000);
        acc = acc + y + m + d;
        i = i + 1;
    }

    // Stability sort over a shuffled-ish vector, five times.
    let mut round = 0;
    while round < 5 {
        let mut v: Vec<i64> = (0i64..100_000).map(|k| (k * 7919) % 1_000_003).collect();
        sort(&mut v);
        acc = acc + v[0] + v[v.len() - 1];
        round = round + 1;
    }

    println!("{}", acc);
}
