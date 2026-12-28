//! What the user is typing, apart from how it is drawn.

use crate::protocol::{Ask, Secret, clean_phrase};
use zeroize::Zeroizing;

const MAX: usize = 256;
pub const MIN_NEW_PIN: usize = 6;

/// The on-screen keyboard: letters, capitals, and two pages for the rest of ASCII.
pub const KEY_PAGES: [[&str; 4]; 3] = [
    ["1234567890", "qwertyuiop", "asdfghjkl", "zxcvbnm"],
    ["1234567890", "QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM"],
    ["!@#$%^&*()", "-_=+[]{}\\|", ";:'\",.<>/?", "`~"],
];

/// What a form is for: an answer to a request, or the user's phrase.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    Request(Ask),
    Phrase,
}

impl Purpose {
    pub fn is_pin(self) -> bool {
        matches!(self, Self::Request(a) if a.is_pin())
    }
}

pub struct Form {
    typed: Zeroizing<String>,
    /// The first of two entries of something new.
    first: Option<Zeroizing<String>>,
    pub error: Option<&'static str>,
}

impl Default for Form {
    fn default() -> Self {
        // Reserved, so that growing leaves no copy behind.
        Self {
            typed: Zeroizing::new(String::with_capacity(MAX)),
            first: None,
            error: None,
        }
    }
}

impl Form {
    pub fn typed(&self) -> &str {
        &self.typed
    }
    pub fn repeating(&self) -> bool {
        self.first.is_some()
    }

    pub fn push(&mut self, purpose: Purpose, text: &str) {
        for c in text.chars() {
            let fits = match purpose {
                Purpose::Request(Ask::Wait | Ask::Confirm) => false,
                p if p.is_pin() => c.is_ascii_digit(),
                _ => !c.is_control(),
            };
            if fits && self.typed.len() + c.len_utf8() <= MAX {
                self.typed.push(c);
                self.error = None;
            }
        }
    }

    pub fn erase(&mut self) {
        self.typed.pop();
        self.error = None;
    }

    /// The finished entry, or `None` with `error` or a second round.
    pub fn submit(&mut self, purpose: Purpose) -> Option<Secret> {
        if purpose == Purpose::Request(Ask::Confirm) {
            return Some(Secret::new("confirm".into()));
        }
        if self.typed.is_empty() || purpose == Purpose::Request(Ask::Wait) {
            return None;
        }
        if purpose == Purpose::Request(Ask::NewPin) && self.typed.len() < MIN_NEW_PIN {
            self.error = Some("Use at least six digits.");
            return None;
        }
        if purpose == Purpose::Phrase && clean_phrase(&self.typed).is_none() {
            self.error = Some("Use at least four characters.");
            return None;
        }
        let Self {
            mut typed, first, ..
        } = std::mem::take(self);
        if matches!(purpose, Purpose::Request(a) if a.is_new()) {
            match first {
                None => {
                    self.first = Some(typed);
                    return None;
                }
                Some(first) if *first != *typed => {
                    self.error = Some("The two entries differ. Start again.");
                    return None;
                }
                Some(_) => {}
            }
        }
        Some(Secret::new(std::mem::take(&mut *typed)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NEW_PIN: Purpose = Purpose::Request(Ask::NewPin);

    fn enter(form: &mut Form, purpose: Purpose, text: &str) -> Option<String> {
        form.push(purpose, text);
        form.submit(purpose).map(|s| s.expose().to_owned())
    }

    #[test]
    fn a_new_pin_is_typed_twice() {
        let mut f = Form::default();
        assert_eq!(enter(&mut f, NEW_PIN, "12345"), None);
        assert!(f.error.is_some());
        assert_eq!(enter(&mut f, NEW_PIN, "x6"), None);
        assert!(f.repeating() && f.typed().is_empty());
        assert_eq!(enter(&mut f, NEW_PIN, "123457"), None);
        assert!(f.error.is_some() && !f.repeating());
        assert_eq!(enter(&mut f, NEW_PIN, "123456"), None);
        assert_eq!(enter(&mut f, NEW_PIN, "123456").as_deref(), Some("123456"));
        assert!(f.typed().is_empty() && !f.repeating());
    }

    #[test]
    fn the_on_screen_keyboard_types_all_of_ascii() {
        let keys: String = KEY_PAGES.iter().flatten().copied().collect();
        for c in '!'..='~' {
            assert!(keys.contains(c), "no key for {c}");
        }
    }

    #[test]
    fn other_entries_are_typed_once() {
        let mut f = Form::default();
        assert_eq!(
            enter(&mut f, Purpose::Request(Ask::Pin), "a12\n34").as_deref(),
            Some("1234")
        );
        assert_eq!(
            enter(&mut f, Purpose::Request(Ask::Passphrase), "é b").as_deref(),
            Some("é b")
        );
        assert_eq!(enter(&mut f, Purpose::Request(Ask::Wait), "1"), None);
        assert_eq!(enter(&mut f, Purpose::Phrase, "abc"), None);
        assert_eq!(enter(&mut f, Purpose::Phrase, "d").as_deref(), Some("abcd"));
        assert_eq!(f.submit(Purpose::Phrase), None);
    }
}
