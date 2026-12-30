//! `ACCOUNTS_ENABLED` from rr-edition.properties, the one switch every app reads too. The servers are built from `rust/` alone,
//! without that file, and have no use for it: off.

use std::path::Path;

fn main() {
    let edition = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../rr-edition.properties");
    if edition.exists() {
        println!("cargo:rerun-if-changed={}", edition.display());
    }
    let on = std::fs::read_to_string(edition).is_ok_and(|text| text.lines().any(|l| l.trim() == "ACCOUNTS_ENABLED=1"));
    println!("cargo:rustc-env=BRIDGEY_ACCOUNTS_ENABLED={}", u8::from(on));
}
