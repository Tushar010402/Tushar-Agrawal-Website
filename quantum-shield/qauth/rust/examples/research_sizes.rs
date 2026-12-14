//! Research harness: per-request authentication material for every
//! comparison profile, as JSON lines (name, properties, header bytes, and the
//! raw header values for HPACK analysis), after checking that each profile's
//! server accepts its own request and refuses a modified body and a replay.
//! Run: cargo run --release --features postgres-state --example research_sizes

#[path = "../benches/common/profiles.rs"]
mod profiles;

use profiles::{all, auth_bytes, BODY};
use serde_json::json;

fn main() {
    for p in all() {
        let headers = p.client(BODY);
        let accepted = p.server(&headers, BODY);
        let replay_refused = !p.server(&headers, BODY);
        let tampered = br#"{"amount_minor":925000,"currency":"EUR","recipient":"acct-evil","reference":"inv-2026-0042"}"#;
        let fresh = p.client(BODY);
        let tamper_refused = !p.server(&fresh, tampered);
        println!(
            "{}",
            json!({
                "profile": p.name(),
                "properties": p.properties(),
                "accepted": accepted,
                "replay_refused": replay_refused,
                "body_tamper_refused": tamper_refused,
                "auth_header_bytes_http1": auth_bytes(&headers),
                "headers": headers.iter().map(|(n, v)| json!([n, v])).collect::<Vec<_>>(),
                // A second request on the same session (fresh proof), for
                // steady-state header-compression analysis.
                "headers_next": p.client(BODY).iter().map(|(n, v)| json!([n, v])).collect::<Vec<_>>(),
            })
        );
    }
}
