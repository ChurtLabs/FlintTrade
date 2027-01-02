//! Opens no zip archive. `Cargo.toml` says why this exists.
//!
//! It has the few names TradeSmart's SDK uses. No [`ZipArchive`] can exist, so
//! the SDK's download of a contract list always ends with "not a zip file".

use std::convert::Infallible;
use std::io::{self, Read};
use std::marker::PhantomData;

/// An archive that can never be made.
pub struct ZipArchive<R> {
    never: Infallible,
    reader: PhantomData<R>,
}

/// A file that can never be read.
pub struct ZipFile {
    never: Infallible,
}

impl<R> ZipArchive<R> {
    /// Refuses every archive.
    pub fn new(_reader: R) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }

    #[expect(
        clippy::len_without_is_empty,
        reason = "the SDK asks only for the length"
    )]
    pub fn len(&self) -> usize {
        match self.never {}
    }

    pub fn by_index(&mut self, _index: usize) -> io::Result<ZipFile> {
        match self.never {}
    }

    pub fn by_index_raw(&mut self, _index: usize) -> io::Result<ZipFile> {
        match self.never {}
    }
}

impl ZipFile {
    pub fn is_dir(&self) -> bool {
        match self.never {}
    }

    pub fn name(&self) -> &str {
        match self.never {}
    }

    pub fn size(&self) -> u64 {
        match self.never {}
    }
}

impl Read for ZipFile {
    fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
        match self.never {}
    }
}
