//! Research comparison: client cost (build one request's authentication
//! material) and server cost (complete per-request verification including
//! the in-memory single-use replay check) for every reference profile.
//! Run: cargo bench --features postgres-state --bench research_profiles
//! Same machine, same body, same replay structure; database cost excluded
//! (measured end to end separately). See research/BENCHMARK-RESULTS.md.

#[path = "common/profiles.rs"]
mod profiles;

use criterion::{criterion_group, criterion_main, BatchSize, Criterion};
use profiles::{all, BODY};

fn bench(c: &mut Criterion) {
    let profiles = all();
    let mut server = c.benchmark_group("server_verify");
    server.sample_size(40);
    for p in &profiles {
        server.bench_function(p.name(), |b| {
            b.iter_batched(
                || p.client(BODY),
                |h| assert!(p.server(&h, BODY)),
                BatchSize::SmallInput,
            )
        });
    }
    server.finish();
    let mut client = c.benchmark_group("client_build");
    client.sample_size(20);
    for p in &profiles {
        client.bench_function(p.name(), |b| b.iter(|| p.client(BODY)));
    }
    client.finish();
}

criterion_group!(benches, bench);
criterion_main!(benches);
