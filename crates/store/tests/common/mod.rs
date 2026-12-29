//! Helpers shared by the tests that work on the recorded sample workspace.

#![allow(dead_code)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use flinttrade_store::{Workspace, WorkspaceLease};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/workspace")
}

pub fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).expect("mkdir");
    for entry in fs::read_dir(from).expect("read_dir") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), &target).expect("copy");
        }
    }
}

/// A private copy of the sample workspace and its lease.
pub struct Sample {
    _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub lease: WorkspaceLease,
}

pub fn sample() -> Sample {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("workspace");
    copy_tree(&fixtures().join("sample"), &root);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).expect("chmod");
    }
    let lease = WorkspaceLease::acquire(&Workspace::at(&root).expect("workspace")).expect("lease");
    Sample {
        _dir: dir,
        root,
        lease,
    }
}

/// The password every recorder uses for its account and its vault.
pub fn recorded_password() -> String {
    let expected = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/vault/expected.json");
    let expected: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(expected).expect("read")).expect("json");
    expected["password"].as_str().expect("password").to_owned()
}

/// The row count of every table of every database in the sample, as
/// recorded.
pub fn recorded_counts() -> BTreeMap<String, BTreeMap<String, usize>> {
    serde_json::from_str(&fs::read_to_string(fixtures().join("rows.json")).expect("rows.json"))
        .expect("rows.json parses")
}

/// Every file under `root` and its bytes. The lease's own lock file is left
/// out: Windows lets nobody read it while the lease is held.
pub fn tree(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut files = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).expect("read_dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                pending.push(path);
            } else if path.file_name() != Some("backend_instance.lock".as_ref()) {
                files.insert(path.clone(), fs::read(&path).expect("read"));
            }
        }
    }
    files
}
