//! Interleaved server-verification measurement for the research profiles.
//!
//! Background load on a shared machine distorts per-benchmark timing windows
//! (criterion measures one profile for several seconds, then the next). Here
//! every round visits every profile in a fresh random order and times a small
//! batch of verifications with both wall-clock and thread CPU time, so all
//! profiles see the same conditions. Paired per-round ratios are reported.
//! Run: cargo run --release --features postgres-state --example research_interleaved -- [rounds] [batch]

#[path = "../benches/common/profiles.rs"]
mod profiles;

use profiles::{all, BODY};
use rand::seq::SliceRandom;
use serde_json::json;
use std::time::Instant;

fn thread_cpu_ns() -> u128 {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid pointer to a timespec owned by this frame.
    let rc = unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut ts) };
    assert_eq!(rc, 0);
    ts.tv_sec as u128 * 1_000_000_000 + ts.tv_nsec as u128
}

fn pct(v: &mut [f64], p: f64) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * p).round() as usize]
}

fn main() {
    let args: Vec<usize> = std::env::args()
        .skip(1)
        .filter_map(|a| a.parse().ok())
        .collect();
    let rounds = *args.first().unwrap_or(&150);
    let batch = *args.get(1).unwrap_or(&16);
    let profiles = all();
    let n = profiles.len();
    let mut wall = vec![Vec::with_capacity(rounds); n];
    let mut cpu = vec![Vec::with_capacity(rounds); n];
    let mut order: Vec<usize> = (0..n).collect();
    let mut rng = rand::thread_rng();
    for _ in 0..rounds {
        order.shuffle(&mut rng);
        for &i in &order {
            let p = &profiles[i];
            let requests: Vec<_> = (0..batch).map(|_| p.client(BODY)).collect();
            let (c0, w0) = (thread_cpu_ns(), Instant::now());
            for h in &requests {
                assert!(p.server(h, BODY), "{} refused its own request", p.name());
            }
            let w = w0.elapsed().as_nanos() as f64 / batch as f64 / 1000.0;
            let c = (thread_cpu_ns() - c0) as f64 / batch as f64 / 1000.0;
            wall[i].push(w);
            cpu[i].push(c);
        }
    }
    let name = |i: usize| profiles[i].name();
    let idx = |s: &str| (0..n).find(|&i| name(i) == s).unwrap();
    let mut rows = Vec::new();
    for i in 0..n {
        rows.push(json!({
            "profile": name(i),
            "cpu_us": {"p50": pct(&mut cpu[i].clone(), 0.5), "p95": pct(&mut cpu[i].clone(), 0.95)},
            "wall_us": {"p50": pct(&mut wall[i].clone(), 0.5), "p95": pct(&mut wall[i].clone(), 0.95),
                        "p99": pct(&mut wall[i].clone(), 0.99)},
        }));
    }
    let mut ratios = Vec::new();
    for (a, b) in [
        ("qauth-v3-compact", "qauth-v3-full"),
        ("qauth-v3-compact", "hybrid-httpsig-digest-reference"),
        ("qauth-v3-compact", "hybrid-httpsig-digest-reference-cached"),
        ("qauth-v3-full", "hybrid-httpsig-digest-reference"),
        ("qauth-v3-compact", "hybrid-dpop-reference"),
        ("qauth-v3-compact", "pq-dpop-mldsa65"),
        ("qauth-v3-compact", "pq-httpsig-digest-mldsa65"),
        ("qauth-v3-compact", "dpop-eddsa"),
    ] {
        let (ia, ib) = (idx(a), idx(b));
        let mut r: Vec<f64> = (0..rounds).map(|k| cpu[ia][k] / cpu[ib][k]).collect();
        ratios.push(json!({"a": a, "b": b,
            "cpu_ratio_p25": pct(&mut r, 0.25), "cpu_ratio_p50": pct(&mut r, 0.5),
            "cpu_ratio_p75": pct(&mut r, 0.75)}));
    }
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "rounds": rounds, "batch": batch,
            "method": "interleaved random order per round; per-request mean of a batch; thread CPU time and wall time",
            "profiles": rows, "paired_cpu_ratios": ratios}))
        .unwrap()
    );
}
