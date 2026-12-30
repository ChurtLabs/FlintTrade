//! The optional download: Python for WebAssembly.

use std::{
    fs::{self, File},
    io::{self, Read as _, Seek as _},
    path::{Path, PathBuf},
};

use flinttrade_sandbox::Sandbox;
use sha2::{Digest as _, Sha256};
use zip::ZipArchive;

/// The exact file to fetch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Download {
    pub url: &'static str,
    pub bytes: u64,
    pub sha256: [u8; 32],
}

#[derive(Debug, thiserror::Error)]
pub enum InstallError {
    #[error("the downloaded file is not the expected one")]
    Different,
    #[error("the downloaded file can't be unpacked: {0}")]
    Unpack(#[from] zip::result::ZipError),
    #[error("the files can't be saved: {0}")]
    Save(#[from] io::Error),
}

/// Where Python is kept, and which one.
#[derive(Debug, Clone)]
pub struct Python {
    place: PathBuf,
    download: Download,
}

/// What is taken from the download, and where it goes.
const TAKEN: [(&str, &str); 2] = [
    ("wasi_python/artifacts/python.wasm", "python.wasm"),
    (
        "wasi_python/artifacts/python-stdlib.zip",
        "library/python315.zip",
    ),
];

impl Python {
    /// wasi-python 0.1.8 (Apache-2.0), the one the box's security test used.
    /// Change it only together with `.github/workflows/sandbox.yml`.
    pub const DOWNLOAD: Download = Download {
        url: "https://files.pythonhosted.org/packages/c1/5b/bc2fb6fdb892246978eb3e6888a4d2ba44f8e49141cb45171b4f6cfacf49/wasi_python-0.1.8-py3-none-any.whl",
        bytes: 129_360_159,
        sha256: *b"\xda\xd2\x50\x93\xf2\x45\x72\x33\x9b\xf2\x25\x0d\xcc\xc8\x25\x98\x7f\xcf\x84\xd8\xd2\x8e\x1d\x7a\x50\xf2\x53\xf2\x4f\x87\xc3\x00",
    };

    /// `place` is a folder that only the user can write in.
    #[must_use]
    pub fn new(place: &Path, download: Download) -> Self {
        Self {
            place: place.to_owned(),
            download,
        }
    }

    /// The folder of this version, which exists once it is installed.
    #[must_use]
    pub fn folder(&self) -> PathBuf {
        let name: String = self.download.sha256[..8]
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        self.place.join(name)
    }

    #[must_use]
    pub fn is_installed(&self) -> bool {
        self.folder().is_dir()
    }

    /// Checks the downloaded file and unpacks what is needed of it. Nothing
    /// is kept of a file that is not exactly the expected one.
    ///
    /// # Errors
    ///
    /// The file is another one, or the folder can't be written.
    pub fn install(&self, file: &Path) -> Result<(), InstallError> {
        // The same open file is checked and unpacked, so that it can't be
        // exchanged in between.
        let mut file = File::open(file)?;
        if file.metadata()?.len() != self.download.bytes {
            return Err(InstallError::Different);
        }
        let mut hash = Sha256::new();
        let mut part = vec![0; 1 << 16];
        loop {
            let read = file.read(&mut part)?;
            if read == 0 {
                break;
            }
            hash.update(&part[..read]);
        }
        if hash.finalize()[..] != self.download.sha256 {
            return Err(InstallError::Different);
        }
        if self.is_installed() {
            return Ok(());
        }
        file.rewind()?;
        let mut wheel = ZipArchive::new(file)?;
        fs::create_dir_all(&self.place)?;
        let unpacked = tempfile::Builder::new()
            .prefix(".new-")
            .tempdir_in(&self.place)?;
        for (name, to) in TAKEN {
            let mut member = wheel.by_name(name)?;
            let to = unpacked.path().join(to);
            if let Some(folder) = to.parent() {
                fs::create_dir_all(folder)?;
            }
            io::copy(&mut member, &mut File::create(to)?)?;
        }
        // It appears whole or not at all.
        fs::rename(unpacked.path(), self.folder())?;
        Ok(())
    }

    /// Deletes every version, and what was compiled from it.
    ///
    /// # Errors
    ///
    /// The folder can't be deleted.
    pub fn remove(&self) -> io::Result<()> {
        match fs::remove_dir_all(&self.place) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// Loads it. The first time takes most of a minute, because it is
    /// compiled for this computer; the result is kept.
    pub(crate) fn open(folder: &Path) -> Result<Sandbox, String> {
        let program = fs::read(folder.join("python.wasm")).map_err(|error| error.to_string())?;
        let python = Sandbox::new(&program, Some(&folder.join("compiled")))
            .map_err(|error| error.to_string())?;
        Ok(python.with_library(&folder.join("library")))
    }
}
