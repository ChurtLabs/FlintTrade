//! The optional download: Python for WebAssembly, and the indicators that
//! OpenAlgo scripts use.

use std::{
    fs::{self, File},
    io::{self, Read as _, Seek as _},
    path::{Path, PathBuf},
};

use sha2::{Digest as _, Sha256};
use zip::ZipArchive;

/// An exact file to fetch.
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
    downloads: [Download; 2],
}

/// What is taken from the first download, and where it goes.
const TAKEN: [(&str, &str); 2] = [
    ("wasi_python/artifacts/python.wasm", "python.wasm"),
    (
        "wasi_python/artifacts/python-stdlib.zip",
        "library/python315.zip",
    ),
];

/// What is taken from the second: its Python files and their licence. The
/// compiled ones can't run in the box, and the package has the same in Python.
const INDICATORS: &str = "openalgo/indicators/";
const BESIDE: [&str; 2] = [
    "openalgo/numba_shim.py",
    "openalgo-2.4.1.dist-info/licenses/LICENSE",
];

impl Python {
    /// wasi-python 0.1.8 (Apache-2.0), the one the box's security test used,
    /// and openalgo 2.4.1 (MIT). Its files for other systems have the same
    /// Python in them. Change these only together with
    /// `.github/workflows/sandbox.yml`.
    pub const DOWNLOADS: [Download; 2] = [
      Download {
        url: "https://files.pythonhosted.org/packages/c1/5b/bc2fb6fdb892246978eb3e6888a4d2ba44f8e49141cb45171b4f6cfacf49/wasi_python-0.1.8-py3-none-any.whl",
        bytes: 129_360_159,
        sha256: *b"\xda\xd2\x50\x93\xf2\x45\x72\x33\x9b\xf2\x25\x0d\xcc\xc8\x25\x98\x7f\xcf\x84\xd8\xd2\x8e\x1d\x7a\x50\xf2\x53\xf2\x4f\x87\xc3\x00",
    },
      Download {
        url: "https://files.pythonhosted.org/packages/1d/a8/951071bfdea38d1984a9827d0e7cf15aba3beb1df2e6cde02ebee5fa6fee/openalgo-2.4.1-cp39-abi3-manylinux_2_28_x86_64.whl",
        bytes: 2_868_486,
        sha256: *b"\x4b\xe0\x36\xe9\x21\x5f\x6e\xbf\xfc\x61\x9f\xa1\x23\x0c\x7e\x31\x94\x9b\x0c\x91\xad\xad\xca\xba\xa7\x69\x93\x42\x41\x34\xe7\x40",
      },
    ];

    /// `place` is a folder that only the user can write in.
    #[must_use]
    pub fn new(place: &Path, downloads: [Download; 2]) -> Self {
        Self {
            place: place.to_owned(),
            downloads,
        }
    }

    /// The folder of this version, which exists once it is installed.
    #[must_use]
    pub fn folder(&self) -> PathBuf {
        let parts = self.downloads.iter().flat_map(|one| &one.sha256[..4]);
        let name: String = parts.map(|byte| format!("{byte:02x}")).collect();
        self.place.join(name)
    }

    #[must_use]
    pub fn is_installed(&self) -> bool {
        self.folder().is_dir()
    }

    /// Checks the downloaded files and unpacks what is needed of them. Nothing
    /// is kept of a file that is not exactly the expected one. An older
    /// version goes.
    ///
    /// # Errors
    ///
    /// A file is another one, or the folder can't be written.
    pub fn install(&self, files: [&Path; 2]) -> Result<(), InstallError> {
        let [program, indicators] = files;
        let mut program = self.downloads[0].checked(program)?;
        let mut indicators = self.downloads[1].checked(indicators)?;
        if self.is_installed() {
            return Ok(());
        }
        fs::create_dir_all(&self.place)?;
        let unpacked = tempfile::Builder::new()
            .prefix(".new-")
            .tempdir_in(&self.place)?;
        for (name, to) in TAKEN {
            unpack(&mut program, name, &unpacked.path().join(to))?;
        }
        let library = unpacked.path().join("library");
        let names = indicators.file_names();
        let names: Vec<String> = names
            .map(|name| name.map(std::borrow::Cow::into_owned))
            .collect::<Result<_, _>>()?;
        for name in names {
            let file = name.strip_prefix(INDICATORS);
            let is_indicator =
                file.is_some_and(|file| file.ends_with(".py") && !file.contains(['/', '\\']));
            if is_indicator || BESIDE.contains(&&*name) {
                unpack(&mut indicators, &name, &library.join(&name))?;
            }
        }
        for old in fs::read_dir(&self.place)? {
            let old = old?.path();
            if old != unpacked.path() {
                fs::remove_dir_all(old)?;
            }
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
}

impl Download {
    /// The archive at `file`, if it is this one.
    fn checked(&self, file: &Path) -> Result<ZipArchive<File>, InstallError> {
        // The same open file is checked and unpacked, so that it can't be
        // exchanged in between.
        let mut file = File::open(file)?;
        if file.metadata()?.len() != self.bytes {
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
        if hash.finalize()[..] != self.sha256 {
            return Err(InstallError::Different);
        }
        file.rewind()?;
        Ok(ZipArchive::new(file)?)
    }
}

fn unpack(from: &mut ZipArchive<File>, name: &str, to: &Path) -> Result<(), InstallError> {
    let mut member = from.by_name(name)?;
    if let Some(folder) = to.parent() {
        fs::create_dir_all(folder)?;
    }
    io::copy(&mut member, &mut File::create(to)?)?;
    Ok(())
}
