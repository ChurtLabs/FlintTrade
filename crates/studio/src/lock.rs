//! FlintTrade's own hashed lock for the managed Studio's Python packages.
//!
//! Upstream pins much of Studio's Python stack only by a minimum version and
//! publishes no hashes, so the same commit can install different bytes from
//! one day to the next. FlintTrade keeps its own lock in `crates/studio/locks`:
//! every PyPI package the chat-only profile ends up with, at one exact
//! version, with the SHA-256 of every file PyPI serves for it, compiled with
//! the pinned uv at [`STUDIO_LOCK_EXCLUDE_NEWER`]
//! (`scripts/compile_studio_lock.py`).
//!
//! The install uses it in three steps (see [`crate::install`]): the pinned
//! installer runs with `UV_EXCLUDE_NEWER` set to the lock's date, so it
//! resolves to the same versions; every locked package is then reinstalled
//! with `--require-hashes --no-deps --reinstall`, so what is installed is the
//! locked bytes; and [`check_freeze`] compares `uv pip freeze` with the lock,
//! so a package missing, extra or at another version stops the install.
//!
//! Outside the lock, and only in these forms, the check accepts what the
//! pinned installer installs from source rather than from PyPI:
//!
//! - Unsloth itself, editable from the checkout ([`Freeze::source`]);
//! - unsloth-zoo at [`UNSLOTH_ZOO_COMMIT`], and Diffusers main at
//!   [`DIFFUSERS_MAIN_COMMIT`] (from git, or its GitHub archive), both
//!   required;
//! - the two data-designer plugins, path-installed from the checkout;
//! - on Linux, triton-kernels from triton's git (the installer names a
//!   branch, so any commit; the Windows installer skips it);
//! - pip, which only Python's own `ensurepip` puts there.
//!
//! This module only reads text; nothing here runs or writes anything.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use crate::pin::{
    DIFFUSERS_MAIN_COMMIT, STUDIO_LOCK_EXCLUDE_NEWER, STUDIO_LOCK_UV_VERSION, UNSLOTH_COMMIT,
    UNSLOTH_ZOO_COMMIT, is_commit_id,
};

/// One compiled lock: one platform, one Python, the chat-only profile.
#[derive(Debug, PartialEq, Eq)]
pub struct Lock {
    /// uv's name for the platform it was compiled for.
    pub target: &'static str,
    /// The Python it was compiled for.
    pub python: &'static str,
    /// The lock file, as committed.
    pub text: &'static str,
}

/// Linux on x86-64 (glibc 2.28 or newer), Python 3.13.
pub static LINUX_X86_64: Lock = Lock {
    target: "x86_64-manylinux_2_28",
    python: "3.13",
    text: include_str!("../locks/x86_64-manylinux_2_28.txt"),
};

/// macOS on Apple Silicon, Python 3.13.
pub static MACOS_ARM64: Lock = Lock {
    target: "aarch64-apple-darwin",
    python: "3.13",
    text: include_str!("../locks/aarch64-apple-darwin.txt"),
};

/// Windows on x86-64, Python 3.13.
pub static WINDOWS_X86_64: Lock = Lock {
    target: "x86_64-pc-windows-msvc",
    python: "3.13",
    text: include_str!("../locks/x86_64-pc-windows-msvc.txt"),
};

/// Every committed lock.
pub static LOCKS: [&Lock; 3] = [&LINUX_X86_64, &MACOS_ARM64, &WINDOWS_X86_64];

/// Why a lock file is not well formed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockError {
    /// A header line is missing or says something else.
    Header {
        /// The header's key.
        key: &'static str,
        /// What it should say.
        wanted: String,
    },
    /// A requirement is not `name==version`.
    NotPinned(String),
    /// A requirement has no `--hash=sha256:` with 64 hex digits.
    NoHash(String),
    /// A package is there twice.
    Twice(String),
    /// No requirement at all.
    Empty,
}

impl fmt::Display for LockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Header { key, wanted } => write!(f, "header `# {key}:` should be {wanted}"),
            Self::NotPinned(line) => write!(f, "not pinned with ==: {line}"),
            Self::NoHash(name) => write!(f, "no sha256 hash for {name}"),
            Self::Twice(name) => write!(f, "{name} is locked twice"),
            Self::Empty => write!(f, "no requirements"),
        }
    }
}

/// A package name as PyPI compares names (PEP 503): lowercase, with runs of
/// `-`, `_` and `.` as one `-`.
#[must_use]
pub fn normalise(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut gap = false;
    for c in name.chars() {
        if matches!(c, '-' | '_' | '.') {
            gap = true;
        } else {
            if gap && !out.is_empty() {
                out.push('-');
            }
            gap = false;
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

fn is_sha256(hex: &str) -> bool {
    hex.len() == 64 && hex.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_name(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

/// Checks the header lines FlintTrade's compile script writes: the Unsloth
/// commit, the target, the Python, the uv and the date must be the pinned
/// ones.
///
/// # Errors
///
/// [`LockError::Header`] for the first that differs or is missing.
pub fn check_header(lock: &Lock) -> Result<(), LockError> {
    let wanted: [(&'static str, String); 5] = [
        (
            "unsloth",
            format!("{} ({UNSLOTH_COMMIT})", crate::pin::UNSLOTH_VERSION),
        ),
        ("target", lock.target.to_owned()),
        ("python", lock.python.to_owned()),
        ("uv", STUDIO_LOCK_UV_VERSION.to_owned()),
        ("exclude-newer", STUDIO_LOCK_EXCLUDE_NEWER.to_owned()),
    ];
    for (key, value) in wanted {
        let line = format!("# {key}: {value}");
        if !lock.text.lines().any(|l| l.trim_end() == line) {
            return Err(LockError::Header { key, wanted: value });
        }
    }
    Ok(())
}

/// The lock's pins, by normalised name, after checking that every
/// requirement is `name==version` with at least one SHA-256.
///
/// # Errors
///
/// [`LockError`] for the first requirement that is not.
pub fn pins(text: &str) -> Result<BTreeMap<String, String>, LockError> {
    let mut pins = BTreeMap::new();
    // The requirement being read, and whether it has a hash yet.
    let mut current: Option<(String, bool)> = None;
    let finish = |current: &mut Option<(String, bool)>| match current.take() {
        Some((name, false)) => Err(LockError::NoHash(name)),
        _ => Ok(()),
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if line.starts_with(char::is_whitespace) {
            let Some((_, hashed)) = current.as_mut() else {
                return Err(LockError::NotPinned(trimmed.to_owned()));
            };
            let option = trimmed.trim_end_matches('\\').trim();
            match option.strip_prefix("--hash=sha256:") {
                Some(hex) if is_sha256(hex) => *hashed = true,
                _ => return Err(LockError::NotPinned(trimmed.to_owned())),
            }
            continue;
        }
        finish(&mut current)?;
        let requirement = trimmed.trim_end_matches('\\').trim();
        let Some((name, version)) = requirement.split_once("==") else {
            return Err(LockError::NotPinned(trimmed.to_owned()));
        };
        if !is_name(name)
            || version.is_empty()
            || version.contains(|c: char| c.is_whitespace() || matches!(c, ';' | '*' | '=' | ','))
        {
            return Err(LockError::NotPinned(trimmed.to_owned()));
        }
        let key = normalise(name);
        if pins.insert(key.clone(), version.to_owned()).is_some() {
            return Err(LockError::Twice(key));
        }
        current = Some((key, false));
    }
    finish(&mut current)?;
    if pins.is_empty() {
        return Err(LockError::Empty);
    }
    Ok(pins)
}

/// One line of `uv pip freeze`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Installed {
    /// `name==version`: from an index.
    Pinned {
        /// The normalised name.
        name: String,
        /// The version.
        version: String,
    },
    /// `-e url`: editable.
    Editable {
        /// Where it is.
        url: String,
    },
    /// `name @ url`: from a URL, a git repository or a path.
    Direct {
        /// The normalised name.
        name: String,
        /// The URL.
        url: String,
    },
}

/// Reads `uv pip freeze`'s lines. A line in no shape `uv pip freeze` writes
/// is returned as the error.
///
/// # Errors
///
/// The first line that cannot be read.
pub fn read_freeze(text: &str) -> Result<Vec<Installed>, String> {
    let mut out = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(url) = line.strip_prefix("-e ") {
            out.push(Installed::Editable {
                url: url.trim().to_owned(),
            });
        } else if let Some((name, url)) = line.split_once(" @ ") {
            let name = name.trim();
            if !is_name(name) {
                return Err(line.to_owned());
            }
            out.push(Installed::Direct {
                name: normalise(name),
                url: url.trim().to_owned(),
            });
        } else if let Some((name, version)) = line.split_once("==") {
            if !is_name(name) || version.is_empty() || version.contains(char::is_whitespace) {
                return Err(line.to_owned());
            }
            out.push(Installed::Pinned {
                name: normalise(name),
                version: version.to_owned(),
            });
        } else {
            return Err(line.to_owned());
        }
    }
    Ok(out)
}

/// What the installed environment must be.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Freeze<'a> {
    /// The lock.
    pub lock: &'a Lock,
    /// Unsloth's checkout, which is installed editable.
    pub source: &'a Path,
}

/// How the environment differs from the lock. Every list is sorted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FreezeMismatch {
    /// Locked, or required from source, and not installed.
    pub missing: Vec<String>,
    /// Installed and neither locked nor accepted from source.
    pub extra: Vec<String>,
    /// Installed at another version than locked: name, locked, installed.
    pub other_version: Vec<(String, String, String)>,
    /// Installed from source, but not from where the pinned installer takes
    /// it: name, where it came from.
    pub other_source: Vec<(String, String)>,
    /// Lines of the freeze that could not be read, or a lock that could not.
    pub unreadable: Vec<String>,
}

impl FreezeMismatch {
    /// Whether nothing differs.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty()
            && self.extra.is_empty()
            && self.other_version.is_empty()
            && self.other_source.is_empty()
            && self.unreadable.is_empty()
    }
}

impl fmt::Display for FreezeMismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut parts = Vec::new();
        if !self.missing.is_empty() {
            parts.push(format!("missing: {}", self.missing.join(", ")));
        }
        if !self.extra.is_empty() {
            parts.push(format!("not in the lock: {}", self.extra.join(", ")));
        }
        for (name, locked, found) in &self.other_version {
            parts.push(format!("{name} is {found}, the lock has {locked}"));
        }
        for (name, url) in &self.other_source {
            parts.push(format!("{name} came from {url}"));
        }
        for line in &self.unreadable {
            parts.push(format!("unreadable: {line}"));
        }
        f.write_str(&parts.join("; "))
    }
}

/// A `file://` URL's path, with `%XX` decoded. On Windows uv writes
/// `file:///C:/…`, which reads here as `/C:/…`; [`windows_form`] takes the
/// slash off.
fn file_path(url: &str) -> Option<String> {
    let rest = url.strip_prefix("file://")?;
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    let path = String::from_utf8(out).ok()?;
    Some(path.trim_end_matches('/').to_owned())
}

/// A Windows path (`C:\…`, or `/C:/…` from a `file:` URL) as the freeze
/// check compares it: from the drive letter, with `/` for `\`, without a
/// trailing `/`, and without case, as Windows compares names. `None` for any
/// other path, which is compared as a [`Path`].
fn windows_form(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let drive_at = usize::from(bytes.first() == Some(&b'/'));
    let drive = bytes.len() >= drive_at + 2
        && bytes[drive_at].is_ascii_alphabetic()
        && bytes[drive_at + 1] == b':';
    drive.then(|| {
        path[drive_at..]
            .replace('\\', "/")
            .trim_end_matches('/')
            .to_lowercase()
    })
}

fn same_path(url: &str, path: &Path) -> bool {
    let Some(found) = file_path(url) else {
        return false;
    };
    let wanted = path.to_string_lossy();
    match (windows_form(&found), windows_form(&wanted)) {
        (Some(found), Some(wanted)) => found == wanted,
        (None, None) => Path::new(&found) == path,
        _ => false,
    }
}

/// `git+<repo>@<commit>`, with an optional `#…` after it.
fn git_commit<'u>(url: &'u str, repos: &[&str]) -> Option<&'u str> {
    let rest = url.strip_prefix("git+")?;
    let (repo, rest) = rest.rsplit_once('@')?;
    if !repos.contains(&repo) {
        return None;
    }
    let commit = rest.split('#').next().unwrap_or(rest);
    is_commit_id(commit).then_some(commit)
}

const ZOO_REPOS: [&str; 2] = [
    "https://github.com/unslothai/unsloth-zoo",
    "https://github.com/unslothai/unsloth-zoo.git",
];
const DIFFUSERS_REPOS: [&str; 2] = [
    "https://github.com/huggingface/diffusers",
    "https://github.com/huggingface/diffusers.git",
];
const TRITON_REPOS: [&str; 2] = [
    "https://github.com/triton-lang/triton",
    "https://github.com/triton-lang/triton.git",
];
const PLUGINS: [&str; 2] = [
    "data-designer-github-repo-seed",
    "data-designer-unstructured-seed",
];

/// Whether a `name @ url` line is one the pinned installer puts there.
fn accepted_direct(name: &str, url: &str, source: &Path) -> bool {
    match name {
        "unsloth-zoo" => git_commit(url, &ZOO_REPOS) == Some(UNSLOTH_ZOO_COMMIT),
        "diffusers" => {
            git_commit(url, &DIFFUSERS_REPOS) == Some(DIFFUSERS_MAIN_COMMIT)
                || url
                    == format!(
                        "https://github.com/huggingface/diffusers/archive/{DIFFUSERS_MAIN_COMMIT}.zip"
                    )
        }
        "triton-kernels" => {
            git_commit(url, &TRITON_REPOS).is_some()
                && url.ends_with("#subdirectory=python/triton_kernels")
        }
        "unsloth" => same_path(url, source),
        _ if PLUGINS.contains(&name) => {
            same_path(url, &source.join("studio/backend/plugins").join(name))
        }
        _ => false,
    }
}

/// Compares `uv pip freeze` with the lock.
///
/// # Errors
///
/// [`FreezeMismatch`] listing every difference.
pub fn check_freeze(freeze: &str, expected: Freeze<'_>) -> Result<(), FreezeMismatch> {
    let mut mismatch = FreezeMismatch::default();
    let locked = match pins(expected.lock.text) {
        Ok(pins) => pins,
        Err(e) => {
            mismatch.unreadable.push(format!("the lock: {e}"));
            return Err(mismatch);
        }
    };
    let installed = match read_freeze(freeze) {
        Ok(lines) => lines,
        Err(line) => {
            mismatch.unreadable.push(line);
            return Err(mismatch);
        }
    };
    let mut seen: BTreeMap<String, ()> = BTreeMap::new();
    let mut editable = false;
    for entry in installed {
        match entry {
            Installed::Editable { url } => {
                if !editable && same_path(&url, expected.source) {
                    editable = true;
                } else {
                    mismatch
                        .other_source
                        .push(("an editable install".to_owned(), url));
                }
            }
            Installed::Pinned { name, version } => {
                match locked.get(&name) {
                    Some(want) if *want == version => {}
                    Some(want) => {
                        mismatch
                            .other_version
                            .push((name.clone(), want.clone(), version))
                    }
                    None if name == "pip" => {}
                    None => mismatch.extra.push(name.clone()),
                }
                seen.insert(name, ());
            }
            Installed::Direct { name, url } => {
                if locked.contains_key(&name) {
                    mismatch.other_source.push((name.clone(), url));
                } else if !accepted_direct(&name, &url, expected.source) {
                    if matches!(
                        name.as_str(),
                        "unsloth-zoo" | "diffusers" | "triton-kernels" | "unsloth"
                    ) || PLUGINS.contains(&name.as_str())
                    {
                        mismatch.other_source.push((name.clone(), url));
                    } else {
                        mismatch.extra.push(name.clone());
                    }
                }
                seen.insert(name, ());
            }
        }
    }
    for name in locked.keys() {
        if !seen.contains_key(name) {
            mismatch.missing.push(name.clone());
        }
    }
    for name in ["unsloth-zoo", "diffusers"] {
        if !seen.contains_key(name) {
            mismatch.missing.push(name.to_owned());
        }
    }
    if !editable && !seen.contains_key("unsloth") {
        mismatch.missing.push("unsloth".to_owned());
    }
    mismatch.missing.sort();
    mismatch.extra.sort();
    mismatch.other_version.sort();
    mismatch.other_source.sort();
    if mismatch.is_empty() {
        Ok(())
    } else {
        Err(mismatch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const SAMPLE: &str = "\
# FlintTrade's hashed lock (a sample)
anyio==4.13.0 \\
    --hash=sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa \\
    --hash=sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
MeCab==0.996.13 \\
    --hash=sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc
typing_extensions==4.16.0 \\
    --hash=sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd
";

    static SAMPLE_LOCK: Lock = Lock {
        target: "x86_64-manylinux_2_28",
        python: "3.13",
        text: SAMPLE,
    };

    fn source() -> PathBuf {
        PathBuf::from("/w/studio/src")
    }

    fn expected(source: &Path) -> Freeze<'_> {
        Freeze {
            lock: &SAMPLE_LOCK,
            source,
        }
    }

    fn good_freeze() -> String {
        format!(
            "anyio==4.13.0\n\
             data-designer-github-repo-seed @ file:///w/studio/src/studio/backend/plugins/data-designer-github-repo-seed\n\
             diffusers @ git+https://github.com/huggingface/diffusers.git@{DIFFUSERS_MAIN_COMMIT}\n\
             mecab==0.996.13\n\
             triton-kernels @ git+https://github.com/triton-lang/triton.git@0123456789abcdef0123456789abcdef01234567#subdirectory=python/triton_kernels\n\
             typing-extensions==4.16.0\n\
             -e file:///w/studio/src\n\
             unsloth-zoo @ git+https://github.com/unslothai/unsloth-zoo@{UNSLOTH_ZOO_COMMIT}\n"
        )
    }

    #[test]
    fn names_compare_as_pypi_compares_them() {
        assert_eq!(normalise("typing_extensions"), "typing-extensions");
        assert_eq!(normalise("MeCab"), "mecab");
        assert_eq!(normalise("jaraco.classes"), "jaraco-classes");
        assert_eq!(normalise("a--_.b"), "a-b");
    }

    #[test]
    fn a_lock_reads_as_pins_with_hashes() {
        let pins = pins(SAMPLE).unwrap();
        assert_eq!(pins.len(), 3);
        assert_eq!(pins["mecab"], "0.996.13");
        assert_eq!(pins["typing-extensions"], "4.16.0");
    }

    #[test]
    fn a_lock_without_pins_or_hashes_is_refused() {
        let hash =
            "    --hash=sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        assert_eq!(
            pins(&format!("anyio>=4 \\\n{hash}\n")),
            Err(LockError::NotPinned("anyio>=4 \\".to_owned()))
        );
        assert_eq!(
            pins("anyio==4.13.0\n"),
            Err(LockError::NoHash("anyio".to_owned()))
        );
        assert_eq!(
            pins("anyio==4.13.0 \\\n    --hash=sha256:abc\n"),
            Err(LockError::NotPinned("--hash=sha256:abc".to_owned()))
        );
        assert!(matches!(
            pins(&format!(
                "anyio==4.13.0 \\\n{hash}\nanyio==4.13.0 \\\n{hash}\n"
            )),
            Err(LockError::Twice(_))
        ));
        assert!(matches!(
            pins(&format!(
                "anyio==4.13.0; python_version >= '3.10' \\\n{hash}\n"
            )),
            Err(LockError::NotPinned(_))
        ));
        assert_eq!(pins("# nothing\n"), Err(LockError::Empty));
    }

    #[test]
    fn the_freeze_reads_pins_editables_and_urls() {
        let lines = read_freeze(&good_freeze()).unwrap();
        assert!(lines.contains(&Installed::Pinned {
            name: "mecab".to_owned(),
            version: "0.996.13".to_owned()
        }));
        assert!(lines.contains(&Installed::Editable {
            url: "file:///w/studio/src".to_owned()
        }));
        assert!(lines.iter().any(|l| matches!(
            l,
            Installed::Direct { name, url } if name == "unsloth-zoo" && url.ends_with(UNSLOTH_ZOO_COMMIT)
        )));
        assert_eq!(
            read_freeze("what is this\n"),
            Err("what is this".to_owned())
        );
    }

    #[test]
    fn the_installed_environment_matching_the_lock_passes() {
        let source = source();
        assert_eq!(check_freeze(&good_freeze(), expected(&source)), Ok(()));
        // pip from ensurepip and the archive route for Diffusers are fine too.
        let other = good_freeze().replace(
            &format!("git+https://github.com/huggingface/diffusers.git@{DIFFUSERS_MAIN_COMMIT}"),
            &format!(
                "https://github.com/huggingface/diffusers/archive/{DIFFUSERS_MAIN_COMMIT}.zip"
            ),
        ) + "pip==26.2\n";
        assert_eq!(check_freeze(&other, expected(&source)), Ok(()));
    }

    #[test]
    fn a_checkout_with_a_space_in_its_path_still_matches() {
        let source = PathBuf::from("/home/a b/studio/src");
        let freeze = good_freeze()
            .replace(
                "-e file:///w/studio/src",
                "-e file:///home/a%20b/studio/src",
            )
            .replace(
                "file:///w/studio/src/studio/backend",
                "file:///home/a%20b/studio/src/studio/backend",
            );
        assert_eq!(check_freeze(&freeze, expected(&source)), Ok(()));
    }

    #[test]
    fn a_windows_checkout_matches_as_uv_writes_it_there() {
        // uv writes `file:///C:/…` with `/`; the plan holds `C:\…`, and
        // Windows does not tell names apart by case.
        let source = PathBuf::from(r"C:\Users\Asha Rao\AppData\Roaming\flinttrade\studio\src");
        let freeze = good_freeze()
            .replace(
                "-e file:///w/studio/src",
                "-e file:///C:/Users/Asha%20Rao/AppData/Roaming/flinttrade/studio/src",
            )
            .replace(
                "file:///w/studio/src/studio/backend",
                "file:///c:/users/asha%20rao/appdata/roaming/flinttrade/studio/src/studio/backend",
            );
        assert_eq!(check_freeze(&freeze, expected(&source)), Ok(()));
        // Another folder, or another drive, is still another source.
        let other = freeze.replace("file:///C:/Users", "file:///D:/Users");
        let mismatch = check_freeze(&other, expected(&source)).unwrap_err();
        assert_eq!(mismatch.missing, ["unsloth"]);
        // A drive path never matches a path without a drive.
        assert!(!same_path("file:///C:/Users", Path::new("/Users")));
        assert!(!same_path("file:///Users", Path::new(r"C:\Users")));
    }

    #[test]
    fn missing_extra_and_other_versions_all_fail() {
        let source = source();
        let freeze = good_freeze()
            .replace("anyio==4.13.0\n", "anyio==4.14.0\n")
            .replace("typing-extensions==4.16.0\n", "")
            + "requests==2.34.2\n";
        let mismatch = check_freeze(&freeze, expected(&source)).unwrap_err();
        assert_eq!(mismatch.missing, ["typing-extensions"]);
        assert_eq!(mismatch.extra, ["requests"]);
        assert_eq!(
            mismatch.other_version,
            [("anyio".to_owned(), "4.13.0".to_owned(), "4.14.0".to_owned())]
        );
        let words = mismatch.to_string();
        assert!(words.contains("missing: typing-extensions"), "{words}");
        assert!(
            words.contains("anyio is 4.14.0, the lock has 4.13.0"),
            "{words}"
        );
    }

    #[test]
    fn source_installs_must_come_from_the_pinned_commits() {
        let source = source();
        let zero = "0000000000000000000000000000000000000000";
        let freeze = good_freeze()
            .replace(UNSLOTH_ZOO_COMMIT, zero)
            .replace(DIFFUSERS_MAIN_COMMIT, zero)
            .replace("-e file:///w/studio/src", "-e file:///elsewhere")
            .replace(
                "mecab==0.996.13",
                "mecab @ https://example.invalid/mecab.whl",
            );
        let mismatch = check_freeze(&freeze, expected(&source)).unwrap_err();
        let names: Vec<&str> = mismatch
            .other_source
            .iter()
            .map(|(n, _)| n.as_str())
            .collect();
        assert_eq!(
            names,
            ["an editable install", "diffusers", "mecab", "unsloth-zoo"]
        );
        // The editable checkout is required.
        assert_eq!(mismatch.missing, ["unsloth"]);
        // A branch name is not a commit.
        let branch = good_freeze().replace(
            &format!("unsloth-zoo@{UNSLOTH_ZOO_COMMIT}"),
            "unsloth-zoo@main",
        );
        let mismatch = check_freeze(&branch, expected(&source)).unwrap_err();
        assert_eq!(mismatch.other_source.len(), 1);
    }

    #[test]
    fn the_source_installs_are_required() {
        let source = source();
        let freeze: String = good_freeze()
            .lines()
            .filter(|l| !l.starts_with("diffusers") && !l.starts_with("unsloth-zoo"))
            .map(|l| format!("{l}\n"))
            .collect();
        let mismatch = check_freeze(&freeze, expected(&source)).unwrap_err();
        assert_eq!(mismatch.missing, ["diffusers", "unsloth-zoo"]);
    }

    #[test]
    fn an_unreadable_freeze_fails() {
        let source = source();
        let mismatch =
            check_freeze("Traceback (most recent call last):\n", expected(&source)).unwrap_err();
        assert_eq!(mismatch.unreadable.len(), 1);
    }

    #[test]
    fn every_committed_lock_is_well_formed_and_dated_as_pinned() {
        for lock in LOCKS {
            check_header(lock).unwrap_or_else(|e| panic!("{}: {e}", lock.target));
            let pins = pins(lock.text).unwrap_or_else(|e| panic!("{}: {e}", lock.target));
            assert!(pins.len() > 100, "{}: {} pins", lock.target, pins.len());
            // What comes from source is never locked from PyPI.
            for name in ["unsloth", "unsloth-zoo", "diffusers", "torch"] {
                assert!(!pins.contains_key(name), "{}: {name}", lock.target);
            }
            // The chat-only stack's own pins are there.
            for name in [
                "transformers",
                "peft",
                "trl",
                "data-designer",
                "huggingface-hub",
            ] {
                assert!(pins.contains_key(name), "{}: {name}", lock.target);
            }
            // Every line is a header comment, a pin or a hash: no `-e`, no URL.
            for line in lock.text.lines() {
                let t = line.trim();
                assert!(
                    t.is_empty()
                        || t.starts_with('#')
                        || t.starts_with("--hash=sha256:")
                        || t.contains("=="),
                    "{}: {line}",
                    lock.target
                );
            }
        }
    }

    #[test]
    fn the_locks_agree_with_the_installer_constraints() {
        // constraints.txt pins these exactly; the locks must have the same.
        for lock in LOCKS {
            let pins = pins(lock.text).unwrap();
            assert_eq!(pins["transformers"], "5.5.0", "{}", lock.target);
            assert_eq!(pins["trl"], "0.23.1", "{}", lock.target);
            assert_eq!(pins["datasets"], "4.3.0", "{}", lock.target);
        }
    }

    #[test]
    fn a_header_with_another_date_is_refused() {
        static OLD: Lock = Lock {
            target: "x86_64-manylinux_2_28",
            python: "3.13",
            text: "# exclude-newer: 2020-01-01T00:00:00Z\nanyio==4.13.0 \\\n    --hash=sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\n",
        };
        assert!(matches!(check_header(&OLD), Err(LockError::Header { .. })));
    }
}
