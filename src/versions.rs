//! What a battle's outcome depends on, in hashes: the engine's sources, the script guest and the house bots. A match
//! record and a kept gauntlet result carry them, so a rerun can say whether it ran the same yardstick.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::house::{source, HOUSE};

/// The SHA-256 of the sources that decide a battle (listed in build.rs), made when this binary was built.
pub fn engine_sha256() -> &'static str {
    env!("BB_ENGINE_SHA256")
}

/// The SHA-256 of the house bots' scripts in this copy of the code, in the ladder's order. A copy with fewer bots
/// (the public one) has another hash.
pub fn house_sha256() -> String {
    let mut h = Sha256::new();
    for b in HOUSE {
        h.update(b.as_bytes());
        h.update([0]);
        h.update(source(b).unwrap_or_default().as_bytes());
        h.update([0]);
    }
    h.finalize().iter().map(|x| format!("{x:02x}")).collect()
}

/// The three hashes as JSON, for match.json and the gauntlet's kept results.
pub fn json() -> Value {
    json!({
        "engine_sha256": engine_sha256(),
        "guest_sha256": crate::sandbox::guest_sha256(),
        "house_sha256": house_sha256(),
    })
}
