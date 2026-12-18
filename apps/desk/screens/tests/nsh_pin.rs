//! Every NSH crate in the desk's lock is the one pinned release. NSH's
//! crates must all be the same release; a mix has broken apps before.

const PINNED: &str = "0.10.1";

#[test]
fn every_nsh_crate_in_the_lock_is_the_pinned_release() {
    let lock = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/../Cargo.lock"))
        .expect("read apps/desk/Cargo.lock");
    let mut name: Option<&str> = None;
    let mut found = 0;
    let mut wrong = Vec::new();
    for line in lock.lines() {
        if let Some(n) = line.strip_prefix("name = \"") {
            name = n.strip_suffix('"');
        } else if let Some(v) = line.strip_prefix("version = \"") {
            if let (Some(n), Some(v)) = (name, v.strip_suffix('"'))
                && (n.starts_with("nsh-") || n == "nsh")
            {
                found += 1;
                if v != PINNED {
                    wrong.push(format!("{n} {v}"));
                }
            }
            name = None;
        }
    }
    assert!(found > 0, "no NSH crates in the lock");
    assert!(wrong.is_empty(), "NSH crates not at {PINNED}: {wrong:?}");
}
