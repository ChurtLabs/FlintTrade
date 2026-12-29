//! The backup file: a wrapped key, then an encrypted, compressed tar.
//!
//! ```text
//! "FLINTTRADE-BACKUP-1\n"
//! four bytes, big-endian: how long the wrapped key is
//! the wrapped key: an age file that the passphrase opens, holding the
//!                  backup's private key
//! the rest:        an age file that the private key opens, holding a
//!                  gzipped tar: one entry a file, manifest.json last
//! ```
//!
//! Writing needs only the public key, so FlintTrade can back up every day
//! without keeping the passphrase or the private key anywhere.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;

use age::secrecy::{ExposeSecret, SecretString};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use sha2::{Digest, Sha256};

use super::{BackupError, Manifest, Result, io_error};
use crate::snapshot::{create_private_dir_all, private_new_file, safe_relative};

const MAGIC: &[u8] = b"FLINTTRADE-BACKUP-1\n";
const MANIFEST: &str = "manifest.json";
/// The most a wrapped key, a manifest and a list of files may be: far above
/// what FlintTrade writes, so a made-up file cannot fill the memory.
const KEY_LIMIT: u32 = 64 * 1024;
const MANIFEST_LIMIT: u64 = 64 << 20;
const FILES_LIMIT: usize = 500_000;
/// The hardest passphrase work a backup may ask for (2^22 is some 4 GiB).
const WORK_LIMIT: u8 = 22;

/// A new key pair: the public half, and the private half wrapped with the
/// passphrase.
pub(super) fn new_key(passphrase: &SecretString, work: u8) -> Result<(String, Vec<u8>)> {
    let identity = age::pq::Identity::generate();
    let mut wrap = age::scrypt::Recipient::new(passphrase.clone());
    wrap.set_work_factor(work);
    let wrapped = age::encrypt(&wrap, identity.to_string().expose_secret().as_bytes())
        .map_err(|error| BackupError::Encrypt(error.to_string()))?;
    Ok((identity.to_public().to_string(), wrapped))
}

/// Unwrap the private key with the passphrase.
fn unwrap_key(wrapped: &[u8], passphrase: &SecretString) -> Result<age::pq::Identity> {
    let mut unlock = age::scrypt::Identity::new(passphrase.clone());
    unlock.set_max_work_factor(WORK_LIMIT);
    let text = age::decrypt(&unlock, wrapped).map_err(|error| match error {
        age::DecryptError::DecryptionFailed
        | age::DecryptError::KeyDecryptionFailed
        | age::DecryptError::NoMatchingKeys => BackupError::WrongPassphrase,
        _ => BackupError::Damaged("its key cannot be read"),
    })?;
    String::from_utf8(text)
        .ok()
        .and_then(|text| text.parse().ok())
        .ok_or(BackupError::Damaged("its key cannot be read"))
}

type Tar = tar::Builder<GzEncoder<age::stream::StreamWriter<BufWriter<File>>>>;

/// A backup being written.
pub(super) struct Writer {
    tar: Tar,
}

impl Writer {
    /// Start the file at `path`, which must not exist.
    pub(super) fn create(path: &Path, public: &str, wrapped: &[u8]) -> Result<Self> {
        let recipient: age::pq::Recipient = public.parse().map_err(|_| BackupError::Settings)?;
        let encryptor =
            age::Encryptor::with_recipients(std::iter::once(&recipient as &dyn age::Recipient))
                .map_err(|error| BackupError::Encrypt(error.to_string()))?;
        let length = u32::try_from(wrapped.len())
            .ok()
            .filter(|length| *length <= KEY_LIMIT)
            .ok_or(BackupError::Settings)?;
        let work = |mut out: BufWriter<File>| {
            out.write_all(MAGIC)?;
            out.write_all(&length.to_be_bytes())?;
            out.write_all(wrapped)?;
            encryptor.wrap_output(out)
        };
        let file = BufWriter::new(private_new_file(path)?);
        let sealed = work(file).map_err(io_error("cannot write", path))?;
        Ok(Self {
            tar: tar::Builder::new(GzEncoder::new(sealed, Compression::default())),
        })
    }

    /// Add the file at `source`, which nothing else may be writing.
    pub(super) fn add(&mut self, name: &str, source: &Path, size: u64) -> io::Result<()> {
        self.append(name, size, File::open(source)?)
    }

    fn append(&mut self, name: &str, size: u64, from: impl Read) -> io::Result<()> {
        let mut header = tar::Header::new_gnu();
        header.set_size(size);
        header.set_mode(0o600);
        header.set_entry_type(tar::EntryType::Regular);
        self.tar.append_data(&mut header, name, from)
    }

    /// Add the manifest, seal the file and put it on the disk.
    pub(super) fn finish(mut self, manifest: &Manifest) -> io::Result<()> {
        let body = serde_json::to_vec(manifest)?;
        self.append(MANIFEST, body.len() as u64, body.as_slice())?;
        let sealed = self.tar.into_inner()?.finish()?;
        let mut out = sealed.finish()?;
        out.flush()?;
        out.get_ref().sync_all()
    }
}

/// What opening a backup needs besides its files: the key it was made with.
pub(super) struct Opened {
    pub(super) manifest: Manifest,
    pub(super) public: String,
    pub(super) wrapped: Vec<u8>,
}

/// Decrypt the backup at `path` into the empty folder `into`, and check that
/// it holds exactly what its manifest lists.
pub(super) fn open(path: &Path, passphrase: &SecretString, into: &Path) -> Result<Opened> {
    let mut file = BufReader::new(File::open(path).map_err(io_error("cannot read", path))?);
    let not_ours = |_| BackupError::NotABackup(path.to_path_buf());
    let mut magic = [0_u8; MAGIC.len()];
    file.read_exact(&mut magic).map_err(not_ours)?;
    if magic != MAGIC {
        return Err(BackupError::NotABackup(path.to_path_buf()));
    }
    let mut length = [0_u8; 4];
    file.read_exact(&mut length).map_err(not_ours)?;
    let length = u32::from_be_bytes(length);
    if length > KEY_LIMIT {
        return Err(BackupError::Damaged("its key cannot be read"));
    }
    let mut wrapped = vec![0_u8; length as usize];
    file.read_exact(&mut wrapped)
        .map_err(|_| BackupError::Damaged("it is cut short"))?;
    let identity = unwrap_key(&wrapped, passphrase)?;
    let sealed = age::Decryptor::new_buffered(file)
        .and_then(|sealed| sealed.decrypt(std::iter::once(&identity as &dyn age::Identity)))
        .map_err(|_| BackupError::Damaged("its contents cannot be decrypted"))?;
    let manifest = extract(GzDecoder::new(sealed), into)?;
    Ok(Opened {
        manifest,
        public: identity.to_public().to_string(),
        wrapped,
    })
}

/// A read of the backup itself that fails means it is cut short or altered:
/// age checks every chunk before it hands any of it over.
fn damaged(_: io::Error) -> BackupError {
    BackupError::Damaged("it is cut short or has been changed")
}

fn extract(stream: impl Read, into: &Path) -> Result<Manifest> {
    const ODD: BackupError = BackupError::Damaged("it holds something FlintTrade never writes");
    let mut tar = tar::Archive::new(stream);
    let mut found: BTreeMap<String, (u64, String)> = BTreeMap::new();
    let mut manifest: Option<Manifest> = None;
    for entry in tar.entries().map_err(damaged)? {
        let mut entry = entry.map_err(damaged)?;
        if manifest.is_some() || !entry.header().entry_type().is_file() {
            return Err(ODD);
        }
        let name = String::from_utf8(entry.path_bytes().into_owned()).map_err(|_| ODD)?;
        if name == MANIFEST {
            let mut body = Vec::new();
            (&mut entry)
                .take(MANIFEST_LIMIT)
                .read_to_end(&mut body)
                .map_err(damaged)?;
            manifest = Some(Manifest::read(&body)?);
            continue;
        }
        let relative = safe_relative(&name).ok_or(ODD)?;
        if found.len() == FILES_LIMIT || found.contains_key(&name) {
            return Err(ODD);
        }
        let target = into.join(relative);
        if let Some(parent) = target.parent() {
            create_private_dir_all(parent)?;
        }
        let mut out = private_new_file(&target)?;
        let mut hasher = Sha256::new();
        let mut size = 0_u64;
        let mut buffer = vec![0_u8; 1 << 16];
        loop {
            let read = entry.read(&mut buffer).map_err(damaged)?;
            if read == 0 {
                break;
            }
            size += read as u64;
            hasher.update(&buffer[..read]);
            out.write_all(&buffer[..read])
                .map_err(io_error("cannot write", &target))?;
        }
        found.insert(name, (size, hex(&hasher.finalize())));
    }
    // To the very end, so the last chunk's mark and gzip's sum are checked.
    io::copy(&mut tar.into_inner(), &mut io::sink()).map_err(damaged)?;
    let manifest = manifest.ok_or(BackupError::Damaged("it is cut short"))?;
    let listed: BTreeMap<String, (u64, String)> = manifest
        .files
        .iter()
        .map(|file| (file.path.clone(), (file.size, file.sha256.clone())))
        .collect();
    if listed != found || listed.len() != manifest.files.len() {
        return Err(BackupError::Damaged("its files differ from its own list"));
    }
    Ok(manifest)
}

pub(super) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes
        .iter()
        .fold(String::with_capacity(bytes.len() * 2), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        })
}
