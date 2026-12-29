//! A masked entry for the account password and the authenticator code.
//!
//! The sign-in form's boxes are the Settings page's masked boxes: the page
//! never sends them text, and each change posts what is typed. This buffer
//! keeps the copy the desk holds until Sign in: its room is set aside once,
//! so filling it never moves the bytes and leaves a copy behind; it is
//! wiped when filled again, taken, cleared or dropped. Nothing here logs,
//! shows or saves it.

use zeroize::Zeroizing;

/// The longest password taken, in characters.
pub const PASSWORD_LIMIT: usize = 128;
/// The longest authenticator or backup code taken, in characters.
pub const CODE_LIMIT: usize = 24;
/// The longest broker key or token taken, in characters.
pub const KEY_LIMIT: usize = 4096;

/// What an entry takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Any printable character.
    Password,
    /// ASCII letters, digits and dashes: a six-digit code or a backup code.
    Code,
    /// A broker's key, token or code: any printable character.
    Key,
}

/// Typed characters, wiped when taken, cleared or dropped.
pub struct SecretEntry {
    kind: Kind,
    bytes: Zeroizing<Vec<u8>>,
    chars: usize,
}

impl SecretEntry {
    /// An empty entry.
    #[must_use]
    pub fn new(kind: Kind) -> Self {
        // Four bytes a character at most, so the buffer never grows.
        Self {
            kind,
            bytes: Zeroizing::new(Vec::with_capacity(Self::limit_of(kind) * 4)),
            chars: 0,
        }
    }

    const fn limit_of(kind: Kind) -> usize {
        match kind {
            Kind::Password => PASSWORD_LIMIT,
            Kind::Code => CODE_LIMIT,
            Kind::Key => KEY_LIMIT,
        }
    }

    /// Adds one character; refuses what this entry does not take, and any
    /// character past the limit.
    pub fn push(&mut self, c: char) -> bool {
        let takes = match self.kind {
            Kind::Password | Kind::Key => !c.is_control(),
            Kind::Code => c.is_ascii_alphanumeric() || c == '-',
        };
        if !takes || self.chars == Self::limit_of(self.kind) {
            return false;
        }
        let mut utf8 = [0_u8; 4];
        let encoded = c.encode_utf8(&mut utf8);
        self.bytes.extend_from_slice(encoded.as_bytes());
        utf8.fill(0);
        self.chars += 1;
        true
    }

    /// Takes what a masked box holds now in place of what it held:
    /// wipes the old, then adds `typed` a character at a time, passing over
    /// what this entry does not take and stopping at its limit. Returns
    /// whether every character was taken.
    pub fn fill(&mut self, typed: &str) -> bool {
        self.clear();
        let mut all = true;
        for c in typed.chars() {
            all &= self.push(c);
        }
        all
    }

    /// How many characters are typed.
    #[cfg(test)]
    #[must_use]
    pub const fn len(&self) -> usize {
        self.chars
    }

    /// Whether nothing is typed.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.chars == 0
    }

    /// The typed bytes, leaving the entry empty. The returned buffer is
    /// wiped when dropped.
    pub fn take(&mut self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(self.bytes.len()));
        out.extend_from_slice(&self.bytes);
        self.clear();
        out
    }

    /// A copy of the typed bytes, wiped when dropped; the entry keeps them,
    /// so a refused try can be mended without typing it all again.
    #[must_use]
    pub fn copy(&self) -> Zeroizing<Vec<u8>> {
        let mut out = Zeroizing::new(Vec::with_capacity(self.bytes.len()));
        out.extend_from_slice(&self.bytes);
        out
    }

    /// Empties and wipes the entry.
    pub fn clear(&mut self) {
        // Zeroizing a Vec wipes its whole capacity and empties it.
        zeroize::Zeroize::zeroize(&mut *self.bytes);
        self.chars = 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_password_takes_any_printable_character() {
        let mut entry = SecretEntry::new(Kind::Password);
        for c in "Ab 9!₹த".chars() {
            assert!(entry.push(c), "{c}");
        }
        assert!(!entry.push('\n'));
        assert!(!entry.push('\u{7}'));
        assert_eq!(entry.len(), 7);
        let taken = entry.take();
        assert_eq!(taken.as_slice(), "Ab 9!₹த".as_bytes());
        assert!(entry.is_empty());
        assert_eq!(entry.take().as_slice(), b"");
    }

    #[test]
    fn entries_stop_at_their_limit_without_growing() {
        let mut entry = SecretEntry::new(Kind::Password);
        let room = entry.bytes.capacity();
        for _ in 0..PASSWORD_LIMIT {
            assert!(entry.push('த'));
        }
        assert!(!entry.push('a'));
        assert_eq!(entry.len(), PASSWORD_LIMIT);
        assert_eq!(entry.bytes.capacity(), room, "the buffer never moves");
        entry.clear();
        assert!(entry.is_empty());
        assert!(entry.bytes.is_empty());
    }

    #[test]
    fn a_code_takes_digits_letters_and_dashes() {
        let mut entry = SecretEntry::new(Kind::Code);
        for c in "1234-ab".chars() {
            assert!(entry.push(c), "{c}");
        }
        for c in [' ', '₹', '!', '.'] {
            assert!(!entry.push(c), "{c}");
        }
        assert_eq!(entry.take().as_slice(), b"1234-ab");
        for _ in 0..CODE_LIMIT {
            assert!(entry.push('7'));
        }
        assert!(!entry.push('7'));
    }

    #[test]
    fn filling_again_wipes_what_was_there_and_passes_over_what_is_not_taken() {
        let mut entry = SecretEntry::new(Kind::Code);
        assert!(entry.fill("123456"));
        assert_eq!(entry.len(), 6);
        // A box that shrank: what it held before is gone.
        assert!(entry.fill("12"));
        assert_eq!(entry.bytes.as_slice(), b"12");
        // A space or a sign is passed over, the rest kept.
        assert!(!entry.fill("123 456"));
        assert_eq!(entry.take().as_slice(), b"123456");
        let mut entry = SecretEntry::new(Kind::Password);
        let room = entry.bytes.capacity();
        assert!(entry.fill("Ab 9!₹"));
        assert!(entry.fill(""));
        assert!(entry.is_empty());
        assert_eq!(entry.bytes.capacity(), room, "the buffer never moves");
    }
}
