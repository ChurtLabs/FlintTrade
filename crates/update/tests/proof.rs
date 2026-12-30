//! The proof, against a real one made by a GitHub workflow. The fixture is
//! from the Sigstore project's sigstore-rust tests (Apache-2.0).

use flinttrade_update::proof::{ProofError, Source, built_in_keys, check};

const PROOF: &str = include_str!("fixtures/github-proof.sigstore.json");
const FILE: &str = "54303491a8418fbed24344b513546182c29b43bf282ceb433af65e2299f9271f";
const BUILT_BY: Source<'_> = Source {
    repository: 1_048_392_115,
    workflow: ".github/workflows/action.yaml",
    git_ref: "refs/heads/main",
};

fn try_it(proof: &str, file: &str, source: Source<'_>) -> Result<(), ProofError> {
    check(&built_in_keys().expect("keys"), proof, file, source)
}

#[test]
fn the_file_github_built_is_accepted() {
    try_it(PROOF, FILE, BUILT_BY).expect("proved");
}

#[test]
fn another_file_or_a_changed_proof_is_refused() {
    let other = "0".repeat(64);
    let refused = try_it(PROOF, &other, BUILT_BY);
    assert!(matches!(refused, Err(ProofError::NotProved(_))));
    assert!(try_it("{}", FILE, BUILT_BY).is_err());
    // One character of the signed statement, or of the signature.
    for field in ["\"payload\":", "\"sig\":"] {
        let at = PROOF.find(field).expect("field") + field.len();
        let at = at + PROOF[at..].find('"').expect("value") + 9;
        let swap = if &PROOF[at..=at] == "A" { "B" } else { "A" };
        let changed = format!("{}{swap}{}", &PROOF[..at], &PROOF[at + 1..]);
        assert!(try_it(&changed, FILE, BUILT_BY).is_err(), "{field}");
    }
}

#[test]
fn a_build_from_anywhere_else_is_refused() {
    let elsewhere = |source| match try_it(PROOF, FILE, source) {
        Err(ProofError::Elsewhere(what)) => what,
        other => panic!("{other:?}"),
    };
    let fork = Source {
        repository: 1,
        ..BUILT_BY
    };
    assert_eq!(elsewhere(fork), "repository");
    let version = Source {
        git_ref: "refs/tags/v0.2.0",
        ..BUILT_BY
    };
    assert_eq!(elsewhere(version), "version");
    let workflow = Source {
        workflow: ".github/workflows/other.yaml",
        ..BUILT_BY
    };
    assert_eq!(elsewhere(workflow), "workflow");
}
