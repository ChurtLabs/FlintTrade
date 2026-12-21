//! flinttrade-core stays free of input and output, so it may depend only on a
//! short, reviewed list of crates. Adding one means editing this list in the
//! same pull request, where a reviewer sees it.

use std::path::Path;

/// Crates flinttrade-core may depend on, and why.
const ALLOWED: &[&str] = &[
    "hmac",         // the order gate's HMAC-SHA256 over the signed tuple, pure computation
    "rust_decimal", // exact prices and quantities
    "serde",        // codes and values cross the Python and JSON boundaries
    "serde_json",   // embedded exchange tables and chart and link-bus contracts, in memory only
    "sha2",         // the master contracts' checksum (SHA-256 of the symbol list), pure computation
    "time",         // IST dates and times, with no clock feature
];

fn section_names(manifest: &str, section: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut inside = false;
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == section;
            continue;
        }
        if inside
            && !line.starts_with('#')
            && let Some((name, _)) = line.split_once('=')
        {
            names.push(name.trim().to_owned());
        }
    }
    names
}

#[test]
fn core_depends_only_on_reviewed_crates() {
    let manifest =
        std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
            .expect("read Cargo.toml");
    let names = section_names(&manifest, "[dependencies]");
    assert!(!names.is_empty());
    let unexpected: Vec<_> = names
        .iter()
        .filter(|name| !ALLOWED.contains(&name.as_str()))
        .collect();
    assert!(
        unexpected.is_empty(),
        "flinttrade-core gained dependencies {unexpected:?}; it must stay free of input and output. \
         Review each one and add it to ALLOWED with a reason."
    );
    // Target-specific or build dependencies would get round the list above.
    for line in manifest.lines().map(str::trim) {
        assert!(
            !(line.starts_with("[target.") || line == "[build-dependencies]"),
            "flinttrade-core must not have {line}"
        );
    }
}
