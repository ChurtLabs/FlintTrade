//! Putting the downloaded Python in place.

use std::{fs, io::Write as _, path::Path};

use flinttrade_script::{Download, InstallError, Python};
use sha2::{Digest as _, Sha256};
use zip::{ZipWriter, write::SimpleFileOptions};

/// A small stand-in for a download, and what it should be.
fn wheel(folder: &Path, name: &str, members: &[(&str, &[u8])]) -> (std::path::PathBuf, Download) {
    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, bytes) in members {
        zip.start_file(*name, SimpleFileOptions::default())
            .expect("a member");
        zip.write_all(bytes).expect("written");
    }
    let bytes = zip.finish().expect("a zip").into_inner();
    let file = folder.join(name);
    fs::write(&file, &bytes).expect("written");
    let download = Download {
        url: "https://example.com/python",
        bytes: bytes.len() as u64,
        sha256: Sha256::digest(&bytes).into(),
    };
    (file, download)
}

const PROGRAM: (&str, &[u8]) = ("wasi_python/artifacts/python.wasm", b"\0asm\x01\0\0\0");
const INDICATORS: [(&str, &[u8]); 5] = [
    ("openalgo/indicators/trend.py", b"trend"),
    ("openalgo/numba_shim.py", b"shim"),
    ("openalgo-2.4.1.dist-info/licenses/LICENSE", b"MIT"),
    ("openalgo/orders.py", b"no"),
    ("openalgo/indicators/../../../out.py", b"no"),
];
const LIBRARY: (&str, &[u8]) = ("wasi_python/artifacts/python-stdlib.zip", b"library");

#[test]
fn the_right_download_is_put_in_place_and_can_be_removed() {
    let folder = tempfile::tempdir().expect("a folder");
    let members = [PROGRAM, LIBRARY, ("other.py", b"no")];
    let (file, download) = wheel(folder.path(), "first", &members);
    let (more, other) = wheel(folder.path(), "second", &INDICATORS);
    let place = folder.path().join("python");
    fs::create_dir_all(place.join("an older one")).expect("written");
    let python = Python::new(&place, [download, other]);
    assert!(!python.is_installed());
    python.install([&file, &more]).expect("installed");
    assert!(python.is_installed());
    let kept = python.folder();
    assert_eq!(
        fs::read(kept.join("python.wasm")).expect("there"),
        PROGRAM.1
    );
    let library = kept.join("library").join("python315.zip");
    assert_eq!(fs::read(library).expect("there"), LIBRARY.1);
    assert_eq!(fs::read_dir(&kept).expect("a folder").count(), 2);
    let openalgo = kept.join("library/openalgo");
    assert_eq!(
        fs::read(openalgo.join("indicators/trend.py")).expect("there"),
        b"trend"
    );
    assert_eq!(fs::read_dir(openalgo).expect("a folder").count(), 2);
    assert_eq!(
        fs::read_dir(&place).expect("a folder").count(),
        1,
        "the older one is gone"
    );

    python
        .install([&file, &more])
        .expect("a second time changes nothing");
    python.remove().expect("removed");
    assert!(!python.is_installed());
    python.remove().expect("nothing left to remove");
}

#[test]
fn another_download_is_refused_and_leaves_nothing() {
    let folder = tempfile::tempdir().expect("a folder");
    let (file, download) = wheel(folder.path(), "first", &[PROGRAM, LIBRARY]);
    let (more, other) = wheel(folder.path(), "second", &INDICATORS);
    let place = folder.path().join("python");
    let mut changed = fs::read(&file).expect("there");
    changed[60] ^= 1;
    fs::write(&file, &changed).expect("written");
    let python = Python::new(&place, [download, other]);
    assert!(matches!(
        python.install([&file, &more]),
        Err(InstallError::Different)
    ));
    changed.push(0);
    fs::write(&file, &changed).expect("written");
    assert!(matches!(
        python.install([&file, &more]),
        Err(InstallError::Different)
    ));
    assert!(!python.is_installed());

    let (file, download) = wheel(folder.path(), "first", &[PROGRAM]);
    let python = Python::new(&place, [download, other]);
    assert!(python.install([&file, &more]).is_err(), "it has no library");
    assert!(!python.is_installed());
    let left = fs::read_dir(&place).map_or(0, Iterator::count);
    assert_eq!(left, 0);
}

#[test]
fn the_real_download_is_the_one_the_security_test_used() {
    let workflow =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../.github/workflows/sandbox.yml");
    let workflow = fs::read_to_string(workflow).expect("the workflow");
    for (name, download) in ["PYTHON", "INDICATORS"].iter().zip(Python::DOWNLOADS) {
        let hash: String = download.sha256.iter().map(|b| format!("{b:02x}")).collect();
        assert!(workflow.contains(&format!("{name}_WHEEL_SHA256: {hash}")));
        assert!(workflow.contains(&format!("{name}_WHEEL: {}", download.url)));
    }
}
