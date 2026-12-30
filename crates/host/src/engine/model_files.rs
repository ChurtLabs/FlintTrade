//! The decision model's files, hashed against the pin.
//!
//! Unsloth Studio says nothing of the files it runs, so FlintTrade hashes
//! the folder itself, before it asks the model anything: the weights and
//! every file beside them that is read with them. A file that is missing or
//! differs, or another one that would be read too, fails the check. What was
//! hashed is then compared by inode, size and time of change, without
//! hashing again, each time the model's standing is asked for.
//!
//! This shows what is on disk. It cannot show that Studio loaded the model
//! from there, which is one reason why Live needs a qualification too.

use std::fmt::Write as _;
use std::fs::{self, File, Metadata};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use flinttrade_core::safety::decision_model::{PINNED_LAYA, PINNED_LAYA_FOLDER};
use sha2::{Digest as _, Sha256};

/// A checkpoint's name in Studio and the sha256 of each file read from it.
#[derive(Debug, Clone, Copy)]
pub struct Pin {
    /// Its exact name in Studio.
    pub model: &'static str,
    /// The name of its folder.
    pub folder: &'static str,
    /// The weights file, then the others: path in the folder and sha256.
    pub files: &'static [(&'static str, &'static str)],
}

impl Pin {
    /// The sha256 of the weights file.
    #[must_use]
    pub fn weights(&self) -> &'static str {
        self.files.first().map_or("", |(_, sha256)| *sha256)
    }
}

/// Laya English at revision `55cf4c4ebb4ebe31b2550e8bdf3bd21b99753851` of
/// `convaiinnovations/laya`, as the Python engine's `laya_policy.toml` pins it.
pub const LAYA: Pin = Pin {
    model: PINNED_LAYA,
    folder: PINNED_LAYA_FOLDER,
    files: &[
        (
            "model.safetensors",
            "891102d372688fc2a094dac56a384bc537b87c63f21f9f3dac0be2b7cbc8d86c",
        ),
        (
            "rl_agent_config.json",
            "ae287b56bbcf5f8c4f4541ae9dfd00c914c4c48b940b8398c3058af37ba92bbd",
        ),
        (
            "encoder/config.json",
            "bf3ab80598fdccf414855a2ce80f22859e4492d06ca8a62ddd1cfb63972f8979",
        ),
        (
            "tokenizer/tokenizer_config.json",
            "50044de60daaa73df97d262e15a40d4faf0160e7d742df64b377877a1320dd12",
        ),
        (
            "tokenizer/tokenizer.json",
            "6c8aaa9a542084f2457eab775d4eeb51f92a70c0fd9de28d5edb0ddec3c08d30",
        ),
    ],
};

/// Why a folder is not the pinned checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// A pinned file is not there or cannot be read.
    Missing,
    /// Another file that would be loaded is there too.
    Extra,
    /// A file is not the pinned one.
    Wrong,
    /// A file changed after it was hashed.
    Changed,
}

impl Fault {
    /// A stable code.
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Missing => "missing",
            Self::Extra => "extra",
            Self::Wrong => "wrong",
            Self::Changed => "changed",
        }
    }
}

/// Every weights file ends in one of these.
const WEIGHTS: [&str; 5] = [".safetensors", ".bin", ".pt", ".pth", ".gguf"];
/// Every file in these is read with the model.
const READ_FOLDERS: [&str; 2] = ["encoder", "tokenizer"];
/// The files read beside the weights, where they are there.
const READ_FILES: [&str; 11] = [
    "rl_agent_config.json",
    "config.json",
    "generation_config.json",
    "tokenizer_config.json",
    "tokenizer.json",
    "special_tokens_map.json",
    "added_tokens.json",
    "vocab.json",
    "merges.txt",
    "chat_template.jinja",
    "preprocessor_config.json",
];

/// The files as they were when they were hashed.
#[derive(Debug, Clone)]
pub struct Checked {
    folder: PathBuf,
    pin: Pin,
    files: Vec<Identity>,
}

/// Which file it is, without reading it. The inode is 0 off Unix.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Identity {
    inode: u64,
    size: u64,
    modified: Option<SystemTime>,
}

impl Identity {
    fn of(about: &Metadata) -> Self {
        #[cfg(unix)]
        let inode = std::os::unix::fs::MetadataExt::ino(about);
        #[cfg(not(unix))]
        let inode = 0;
        Self {
            inode,
            size: about.len(),
            modified: about.modified().ok(),
        }
    }
}

/// Hashes the files of `pin` in `folder`. It takes seconds: don't call it
/// on a thread that serves others.
///
/// # Errors
///
/// [`Fault`].
pub fn check(folder: &Path, pin: &Pin) -> Result<Checked, Fault> {
    if has_another(folder, pin).map_err(|_| Fault::Missing)? {
        return Err(Fault::Extra);
    }
    let mut files = Vec::with_capacity(pin.files.len());
    for (name, expected) in pin.files {
        let (identity, found) = hash(&folder.join(name)).map_err(|_| Fault::Missing)?;
        if found != *expected {
            return Err(Fault::Wrong);
        }
        files.push(identity);
    }
    Ok(Checked {
        folder: folder.to_owned(),
        pin: *pin,
        files,
    })
}

impl Checked {
    /// Whether no file changed since and none was added. It does not hash.
    #[must_use]
    pub fn holds(&self) -> bool {
        self.pin
            .files
            .iter()
            .zip(&self.files)
            .all(|((name, _), before)| {
                fs::metadata(self.folder.join(name)).is_ok_and(|now| Identity::of(&now) == *before)
            })
            && has_another(&self.folder, &self.pin).is_ok_and(|another| !another)
    }
}

/// What the file is, read before its content, and its sha256.
fn hash(path: &Path) -> io::Result<(Identity, String)> {
    let mut file = File::open(path)?;
    let identity = Identity::of(&file.metadata()?);
    let mut digest = Sha256::new();
    let mut part = vec![0; 1 << 20];
    loop {
        let read = file.read(&mut part)?;
        let Some(read) = part.get(..read).filter(|read| !read.is_empty()) else {
            break;
        };
        digest.update(read);
    }
    let mut text = String::with_capacity(64);
    for byte in digest.finalize() {
        // Writing to a String cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    Ok((identity, text))
}

/// Whether `folder` holds a file that would be read and is not in `pin`.
fn has_another(folder: &Path, pin: &Pin) -> io::Result<bool> {
    let pinned = |name: &str| pin.files.iter().any(|(file, _)| *file == name);
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Follows a link, as reading the model does.
        if fs::metadata(entry.path()).is_ok_and(|about| about.is_dir()) {
            if !READ_FOLDERS.contains(&name.as_str()) {
                continue;
            }
            for inner in fs::read_dir(entry.path())? {
                // A folder in here is never pinned either.
                let inner = inner?.file_name();
                if !pinned(&format!("{name}/{}", inner.to_string_lossy())) {
                    return Ok(true);
                }
            }
        } else if !pinned(&name)
            && (READ_FILES.contains(&name.as_str())
                || name.ends_with(".index.json")
                || WEIGHTS.iter().any(|end| name.ends_with(end)))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// A checkpoint of three small files, `weights`, `config` and `words`.
    pub(crate) const SMALL: Pin = Pin {
        model: "laya-ft:small",
        folder: "small",
        files: &[
            (
                "model.safetensors",
                "9a129038d9a00aed0cf6a7ea059ca50a813449061ab87848cf1a13eafdf33b2c",
            ),
            (
                "rl_agent_config.json",
                "b79606fb3afea5bd1609ed40b622142f1c98125abcfe89a76a661b0e8e343910",
            ),
            (
                "tokenizer/tokenizer.json",
                "dba36bffa5cab0f922d087a3aeb179f9d4e745df40b323e1b1471402848c8a3e",
            ),
        ],
    };

    /// Writes [`SMALL`]'s files in a folder of its name.
    pub(crate) fn small(root: &Path) -> PathBuf {
        let folder = root.join(SMALL.folder);
        fs::create_dir_all(folder.join("tokenizer")).expect("folders");
        for (name, text) in [
            ("model.safetensors", "weights"),
            ("rl_agent_config.json", "config"),
            ("tokenizer/tokenizer.json", "words"),
        ] {
            fs::write(folder.join(name), text).expect("file");
        }
        folder
    }

    #[test]
    fn the_pinned_files_pass_until_one_changes() {
        let dir = tempfile::tempdir().expect("dir");
        let folder = small(dir.path());
        // What is not read with the model is left alone.
        fs::write(folder.join("README.md"), "about").expect("file");
        let checked = check(&folder, &SMALL).expect("the pinned files");
        assert!(checked.holds());
        fs::write(folder.join("rl_agent_config.json"), "another").expect("file");
        assert!(!checked.holds(), "changed");
        let checked = check(&small(dir.path()), &SMALL).expect("put back");
        fs::write(folder.join("adapter.safetensors"), "x").expect("file");
        assert!(!checked.holds(), "one more");
        fs::remove_file(folder.join("adapter.safetensors")).expect("removed");
        assert!(checked.holds());
        fs::remove_file(folder.join("model.safetensors")).expect("removed");
        assert!(!checked.holds(), "gone");
    }

    #[test]
    fn a_file_put_in_anothers_place_is_a_change() {
        let dir = tempfile::tempdir().expect("dir");
        let folder = small(dir.path());
        let weights = folder.join("model.safetensors");
        let checked = check(&folder, &SMALL).expect("the pinned files");
        // The same size and the same time.
        let modified = fs::metadata(&weights).and_then(|m| m.modified());
        let other = dir.path().join("other");
        fs::write(&other, "WEIGHTS").expect("file");
        let file = File::options().write(true).open(&other).expect("open");
        file.set_modified(modified.expect("time")).expect("set");
        fs::rename(&other, &weights).expect("moved");
        assert_eq!(checked.holds(), cfg!(not(unix)));
    }

    #[test]
    fn a_folder_that_is_not_the_pinned_one_fails() {
        let dir = tempfile::tempdir().expect("dir");
        let missing = dir.path().join("nowhere");
        assert_eq!(check(&missing, &SMALL).err(), Some(Fault::Missing));
        let folder = small(dir.path());
        fs::write(folder.join("model.safetensors"), "WEIGHTS").expect("file");
        assert_eq!(check(&folder, &SMALL).err(), Some(Fault::Wrong));
        small(dir.path());
        fs::remove_file(folder.join("tokenizer/tokenizer.json")).expect("removed");
        assert_eq!(check(&folder, &SMALL).err(), Some(Fault::Missing));
        for extra in [
            "adapter.safetensors",
            "pytorch_model.bin",
            "model.safetensors.index.json",
            "config.json",
            "tokenizer/deep/vocab.txt",
            "encoder/config.json",
        ] {
            small(dir.path());
            let path = folder.join(extra);
            fs::create_dir_all(path.parent().expect("parent")).expect("folders");
            fs::write(&path, "x").expect("file");
            assert_eq!(check(&folder, &SMALL).err(), Some(Fault::Extra), "{extra}");
            fs::remove_file(path).expect("removed");
        }
    }

    #[test]
    fn the_pin_is_the_python_engines() {
        let policy = include_str!(
            "../../../../packages/services/engine/src/flinttrade_engine/laya_policy.toml"
        );
        assert_eq!(LAYA.model.strip_prefix("laya-ft:"), Some(LAYA.folder));
        for (name, sha256) in LAYA.files {
            assert!(policy.contains(name), "{name}");
            assert!(policy.contains(sha256), "{name}");
        }
    }
}
