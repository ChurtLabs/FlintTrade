//! A masked entry for the account password and the authenticator code.
//!
//! The desk's text boxes keep their text in shared strings that are never
//! wiped, so the sign-in form takes key presses into this buffer instead,
//! as the PIN lock does. Its room is set aside once, so typing never moves
//! the bytes and leaves a copy behind; it is wiped when taken, cleared or
//! dropped. It shows only how many characters are typed. Pasting is not
//! taken: a clipboard copy of a password would outlive the desk.

use gpui_kit::Keystroke;
#[cfg(test)]
use gpui_kit::Modifiers;
use zeroize::Zeroizing;

/// The longest password taken, in characters.
pub const PASSWORD_LIMIT: usize = 128;
/// The longest authenticator or backup code taken, in characters.
pub const CODE_LIMIT: usize = 24;

/// What an entry takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// Any printable character.
    Password,
    /// ASCII letters, digits and dashes: a six-digit code or a backup code.
    Code,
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
        }
    }

    /// Adds one character; refuses what this entry does not take, and any
    /// character past the limit.
    pub fn push(&mut self, c: char) -> bool {
        let takes = match self.kind {
            Kind::Password => !c.is_control(),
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

    /// Removes the last character, wiping its bytes.
    pub fn pop(&mut self) {
        let Some(start) = self.bytes.iter().rposition(|&byte| byte & 0xC0 != 0x80) else {
            return;
        };
        self.bytes[start..].fill(0);
        self.bytes.truncate(start);
        self.chars -= 1;
    }

    /// How many characters are typed.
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

    /// Empties and wipes the entry.
    pub fn clear(&mut self) {
        // Zeroizing a Vec wipes its whole capacity and empties it.
        zeroize::Zeroize::zeroize(&mut *self.bytes);
        self.chars = 0;
    }
}

/// The character a key press types, if it types one: no Ctrl, Alt, Cmd or
/// Fn held, so shortcuts such as paste never type.
#[must_use]
pub fn typed_char(keystroke: &Keystroke) -> Option<char> {
    let m = &keystroke.modifiers;
    if m.control || m.alt || m.platform || m.function {
        return None;
    }
    let text = keystroke.key_char.as_deref()?;
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if !c.is_control() => Some(c),
        _ => None,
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
        entry.pop();
        entry.pop();
        assert_eq!(entry.len(), 5);
        let taken = entry.take();
        assert_eq!(taken.as_slice(), "Ab 9!".as_bytes());
        assert!(entry.is_empty());
        assert_eq!(entry.take().as_slice(), b"");
        entry.pop();
        assert!(entry.is_empty());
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

    fn key(key: &str, key_char: Option<&str>, modifiers: Modifiers) -> Keystroke {
        Keystroke {
            modifiers,
            key: key.into(),
            key_char: key_char.map(Into::into),
        }
    }

    #[test]
    fn shortcuts_never_type() {
        let none = Modifiers::none();
        assert_eq!(typed_char(&key("v", Some("v"), none)), Some('v'));
        assert_eq!(typed_char(&key("space", Some(" "), none)), Some(' '));
        assert_eq!(typed_char(&key("v", Some("v"), Modifiers::control())), None);
        assert_eq!(typed_char(&key("v", Some("v"), Modifiers::command())), None);
        assert_eq!(typed_char(&key("enter", None, none)), None);
        assert_eq!(typed_char(&key("enter", Some("\n"), none)), None);
    }

    #[test]
    fn backspace_removes_whole_characters() {
        let mut entry = SecretEntry::new(Kind::Password);
        for c in "a₹".chars() {
            entry.push(c);
        }
        entry.pop();
        assert_eq!(entry.bytes.as_slice(), b"a");
        assert_eq!(entry.len(), 1);
        entry.pop();
        assert!(entry.bytes.is_empty());
    }
}
