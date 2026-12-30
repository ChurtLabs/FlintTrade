//! Putting the downloaded Python in place.

use std::{fs, io::Write as _, path::Path};

use flinttrade_script::{Download, InstallError, Python};
use sha2::{Digest as _, Sha256};
use zip::{ZipWriter, write::SimpleFileOptions};

/// A small stand-in for the download, and what it should be.
fn wheel(folder: &Path, members: &[(&str, &[u8])]) -> (std::path::PathBuf, Download) {
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in members {
        zip.start_file(*name, SimpleFileOptions::default())
            .expect("a member");
        zip.write_all(bytes).expect("written");
    }
    let bytes = zip.finish().expect("a zip").into_inner();
    let file = folder.join("download");
    fs::write(&file, &bytes).expect("written");
    let download = Download {
        url: "https://example.com/python",
        bytes: bytes.len() as u64,
        sha256: Sha256::digest(&bytes).into(),
    };
    (file, download)
}

const PROGRAM: (&str, &[u8]) = ("wasi_python/artifacts/python.wasm", b"\0asm\x01\0\0\0");
const LIBRARY: (&str, &[u8]) = ("wasi_python/artifacts/python-stdlib.zip", b"library");

#[test]
fn the_right_download_is_put_in_place_and_can_be_removed() {
    let folder = tempfile::tempdir().expect("a folder");
    let (file, download) = wheel(folder.path(), &[PROGRAM, LIBRARY, ("other.py", b"no")]);
    let python = Python::new(&folder.path().join("python"), download);
    assert!(!python.is_installed());
    python.install(&file).expect("installed");
    assert!(python.is_installed());
    let kept = python.folder();
    assert_eq!(
        fs::read(kept.join("python.wasm")).expect("there"),
        PROGRAM.1
    );
    let library = kept.join("library").join("python315.zip");
    assert_eq!(fs::read(library).expect("there"), LIBRARY.1);
    assert_eq!(fs::read_dir(&kept).expect("a folder").count(), 2);

    python
        .install(&file)
        .expect("a second time changes nothing");
    python.remove().expect("removed");
    assert!(!python.is_installed());
    python.remove().expect("nothing left to remove");
}

#[test]
fn another_download_is_refused_and_leaves_nothing() {
    let folder = tempfile::tempdir().expect("a folder");
    let (file, download) = wheel(folder.path(), &[PROGRAM, LIBRARY]);
    let place = folder.path().join("python");
    let mut changed = fs::read(&file).expect("there");
    changed[60] ^= 1;
    fs::write(&file, &changed).expect("written");
    let python = Python::new(&place, download);
    assert!(matches!(
        python.install(&file),
        Err(InstallError::Different)
    ));
    changed.push(0);
    fs::write(&file, &changed).expect("written");
    assert!(matches!(
        python.install(&file),
        Err(InstallError::Different)
    ));
    assert!(!python.is_installed());

    let (file, download) = wheel(folder.path(), &[PROGRAM]);
    let python = Python::new(&place, download);
    assert!(python.install(&file).is_err(), "it has no library");
    assert!(!python.is_installed());
    let left = fs::read_dir(&place).map_or(0, Iterator::count);
    assert_eq!(left, 0);
}

#[test]
fn the_real_download_is_the_one_the_security_test_used() {
    let workflow =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/sandbox.yml");
    let workflow = fs::read_to_string(workflow).expect("the workflow");
    let download = Python::DOWNLOAD;
    let hash: String = download.sha256.iter().map(|b| format!("{b:02x}")).collect();
    assert!(workflow.contains(&format!("PYTHON_WHEEL_SHA256: {hash}")));
    assert!(workflow.contains(&format!("PYTHON_WHEEL: {}", download.url)));
}
