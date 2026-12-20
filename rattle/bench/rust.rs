//! The Rust side of the benchmark: the same workload as bench/src/main.rt,
//! over the shipping civil.rs and sort.rs. Run with `civil`, `sort` or `all`.

#[path = "../../src/civil.rs"]
mod civil;
#[path = "../../src/sort.rs"]
mod sort;

use civil::*;
use sort::*;

fn civil_work() -> i64 {
    let mut acc: i64 = 0;
    let n: i64 = 3_000_000;
    let mut i: i64 = 0;
    while i < n {
        acc = acc + days_from_civil(1970 + i % 100, 1 + i % 12, 1 + i % 28);
        let (y, m, d) = civil_from_days(i * 7 - 100_000);
        acc = acc + y + m + d;
        i = i + 1;
    }
    acc
}

fn sort_work() -> i64 {
    let mut acc: i64 = 0;
    let mut round = 0;
    while round < 5 {
        let mut v: Vec<i64> = (0i64..100_000).map(|k| (k * 7919) % 1_000_003).collect();
        sort(&mut v);
        acc = acc + v[0] + v[v.len() - 1];
        round = round + 1;
    }
    acc
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let mode = if args.len() > 1 { args[1].clone() } else { "all".to_string() };
    let acc = if mode == "civil" {
        civil_work()
    } else if mode == "sort" {
        sort_work()
    } else {
        civil_work() + sort_work()
    };
    println!("{}", acc);
}
